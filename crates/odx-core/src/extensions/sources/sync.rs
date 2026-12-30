//! Preview and application of a source's drafts. Both run the same `upsert`, so what the user
//! reviews is what is applied.
use super::*;
use crate::{
    config::{CredentialProvider, EnvironmentSourceRef, Protocol, WriteMode},
    headers::is_sensitive,
};
use std::collections::BTreeSet;

pub(super) struct SourceSync<'a> {
    pub plugin: &'a Plugin,
    pub source: &'a PluginEnvironmentSource,
    /// Every installed plugin, enabled or not: a reference to any other is orphaned.
    pub installed: &'a [Plugin],
}

/// What importing one draft did to one environment.
struct Upsert {
    index: usize,
    /// `None` for a new environment.
    before: Option<Environment>,
    retarget: bool,
    /// The target, the headers or the provider changed, not only labels.
    connection: bool,
}

fn target(env: &Environment) -> (&str, &str, &str) {
    (env.url.trim_end_matches('/'), &env.database, &env.login)
}

/// The headers a source can manage: enabled and not sensitive, in a stable order.
fn visible_headers(env: &Environment) -> Vec<(String, &str)> {
    let mut out: Vec<_> = env
        .headers
        .iter()
        .filter(|h| h.enabled && !is_sensitive(&h.name))
        .map(|h| (h.name.to_ascii_lowercase(), h.value.as_str()))
        .collect();
    out.sort();
    out
}

fn tag_set(tags: &[String]) -> BTreeSet<&str> {
    tags.iter().map(String::as_str).collect()
}

impl SourceSync<'_> {
    /// The external key of an environment that belongs to this source.
    fn key_of<'e>(&self, env: &'e Environment) -> Option<&'e str> {
        env.source
            .as_ref()
            .filter(|s| s.plugin_id == self.plugin.id && s.source_id == self.source.id)
            .map(|s| s.external_key.as_str())
    }

    fn is_installed(&self, plugin_id: &str) -> bool {
        self.installed.iter().any(|p| p.id == plugin_id)
    }

    /// The environment a draft updates: its own, or one with the same target whose source plugin is
    /// gone (a reinstalled plugin has a new id).
    fn find(&self, envs: &[Environment], draft: &EnvironmentSourceDraft) -> Option<usize> {
        let key = draft.external_key.as_str();
        if let Some(index) = envs.iter().position(|e| self.key_of(e) == Some(key)) {
            return Some(index);
        }
        envs.iter()
            .enumerate()
            .filter_map(|(index, env)| {
                let source = env.source.as_ref()?;
                let same = target(env) == (draft.url.as_str(), &draft.database, &draft.login);
                (same && !self.is_installed(&source.plugin_id))
                    .then_some((source.external_key != key, index))
            })
            .min()
            .map(|(_, index)| index)
    }

    /// The provider after importing `draft`. A flow of another installed plugin is the user's own
    /// choice: a source neither unlinks nor replaces it.
    fn provider(
        &self,
        draft: &EnvironmentSourceDraft,
        current: Option<&CredentialProvider>,
    ) -> Option<CredentialProvider> {
        let kept =
            current.filter(|p| p.plugin_id != self.plugin.id && self.is_installed(&p.plugin_id));
        match draft.credential_flow_id.as_deref() {
            Some(flow) if kept.is_none() => (!flow.is_empty()).then(|| CredentialProvider {
                plugin_id: self.plugin.id.clone(),
                flow_id: flow.to_owned(),
            }),
            _ => current.cloned(),
        }
    }

    /// Create or update the environment of `draft`, leaving `envs` as it was on error.
    /// Names are not checked: only the final state of a whole import has to be unique.
    fn upsert(
        &self,
        envs: &mut Vec<Environment>,
        draft: &EnvironmentSourceDraft,
    ) -> Result<Upsert> {
        let found = self.find(envs, draft);
        let before = found.map(|index| envs[index].clone());
        let mut env = before.clone().unwrap_or_else(|| Environment {
            id: Uuid::new_v4().to_string(),
            protocol: Protocol::Auto,
            context: Value::Object(Default::default()),
            write_mode: WriteMode::ReadOnly,
            revision: 1,
            credential_revision: 1,
            ..Default::default()
        });

        let retarget = target(&env) != (draft.url.as_str(), &draft.database, &draft.login);
        env.name = draft.name.clone();
        if retarget {
            env.url = draft.url.clone();
            env.database = draft.database.clone();
            env.login = draft.login.clone();
        }
        if let Some(project) = &draft.project {
            env.project = (!project.is_empty()).then(|| project.clone());
        }
        if let Some(stage) = &draft.stage {
            env.stage = parse_stage(stage);
        }
        if let Some(tags) = &draft.tags
            && tag_set(tags) != tag_set(&env.tags)
        {
            env.tags = tags.clone();
        }
        env.source = Some(EnvironmentSourceRef {
            plugin_id: self.plugin.id.clone(),
            source_id: self.source.id.clone(),
            external_key: draft.external_key.clone(),
        });

        let provider = self.provider(draft, env.credential_provider.as_ref());
        let provider_changed = provider != env.credential_provider;
        // A flow may have captured these headers: they go with the target or the flow they were for.
        if retarget || (provider_changed && env.credential_provider.is_some()) {
            env.headers.retain(|h| !is_sensitive(&h.name));
        }
        env.credential_provider = provider;
        let mut headers_changed = false;
        if let Some(headers) = &draft.headers {
            let mut wanted: Vec<_> = headers
                .iter()
                .map(|h| (h.name.to_ascii_lowercase(), h.value.as_str()))
                .collect();
            wanted.sort();
            headers_changed = wanted != visible_headers(&env);
            if headers_changed {
                // Keep what the source cannot manage: sensitive headers and ones the user turned off.
                env.headers.retain(|h| {
                    is_sensitive(&h.name)
                        || (!h.enabled
                            && !headers.iter().any(|n| n.name.eq_ignore_ascii_case(&h.name)))
                });
                env.headers.extend(headers.iter().map(header_entry));
                crate::headers::validate(&env.headers)
                    .map_err(|err| invalid(format!("headers: {err}")))?;
            }
        }
        if retarget {
            env.secret = Default::default();
            env.needs_sign_in = env.credential_provider.is_some();
            env.credential_expires_at = None;
            env.detected_protocol = None;
            env.write_mode = WriteMode::ReadOnly;
            env.write_until = None;
        } else if provider_changed {
            env.needs_sign_in = env.credential_provider.is_some() && env.secret.is_empty();
            env.credential_expires_at = None;
        }

        let index = match found {
            Some(index) => {
                envs[index] = env;
                index
            }
            None => {
                envs.push(env);
                envs.len() - 1
            }
        };
        Ok(Upsert {
            index,
            before,
            retarget,
            connection: retarget || provider_changed || headers_changed,
        })
    }

    /// Added / changed / unchanged / removed between stored environments and the source's rows.
    pub fn diff(&self, existing: &[Environment], rows: SourceRows) -> EnvironmentSourceDiff {
        let SourceRows {
            drafts,
            mut skipped,
        } = rows;
        // A row that cannot be read is not a missing one: its environment is never offered for removal.
        let sent: HashSet<String> = drafts
            .iter()
            .map(|d| &d.external_key)
            .chain(skipped.iter().map(|s| &s.external_key))
            .cloned()
            .collect();
        let removed: Vec<SourceDiffRemoved> = existing
            .iter()
            .filter_map(|env| {
                let key = self.key_of(env).filter(|key| !sent.contains(*key))?;
                Some(SourceDiffRemoved {
                    environment_id: env.id.clone(),
                    name: env.name.clone(),
                    external_key: key.to_owned(),
                })
            })
            .collect();

        let mut after = existing.to_vec();
        let mut imported = Vec::new();
        for draft in drafts {
            match self.upsert(&mut after, &draft) {
                Ok(done) => imported.push((draft, done)),
                Err(err) => skipped.push(SourceDiffSkipped {
                    external_key: draft.external_key,
                    reason: err.to_string(),
                }),
            }
        }
        let name_conflicts = name_conflicts(&after, &imported, &removed);

        let (mut added, mut changed, mut unchanged) = (Vec::new(), Vec::new(), 0);
        for (draft, done) in imported {
            let Some(before) = done.before else {
                added.push(draft);
                continue;
            };
            let fields = self.changed_fields(&before, &after[done.index]);
            if fields.is_empty() {
                unchanged += 1;
                continue;
            }
            let mut item = SourceDiffChanged {
                environment_id: before.id.clone(),
                current_name: before.name.clone(),
                draft,
                changes: Vec::new(),
                retarget: done.retarget,
                before: BTreeMap::new(),
                after: BTreeMap::new(),
            };
            for (field, old, new) in fields {
                item.changes.push(field.to_owned());
                item.before.insert(field.to_owned(), old);
                item.after.insert(field.to_owned(), new);
            }
            changed.push(item);
        }
        EnvironmentSourceDiff {
            plugin_id: self.plugin.id.clone(),
            plugin_name: self.plugin.name.clone(),
            source_id: self.source.id.clone(),
            source_label: self.source.label.clone(),
            added,
            changed,
            unchanged,
            removed,
            skipped,
            name_conflicts,
        }
    }

    /// Name and display text, before and after, of each field that differs.
    fn changed_fields(
        &self,
        before: &Environment,
        after: &Environment,
    ) -> Vec<(&'static str, String, String)> {
        type Show<'s> = &'s dyn Fn(&Environment) -> String;
        let (old, new) = (before, after);
        let fields: [(&'static str, bool, Show); 10] = [
            ("name", old.name != new.name, &|e| e.name.clone()),
            ("url", target(old).0 != target(new).0, &|e| e.url.clone()),
            ("database", old.database != new.database, &|e| {
                e.database.clone()
            }),
            ("login", old.login != new.login, &|e| e.login.clone()),
            ("project", old.project != new.project, &|e| {
                e.project.clone().unwrap_or_default()
            }),
            ("stage", old.stage != new.stage, &|e| {
                links::stage_name(e.stage).to_owned()
            }),
            ("tags", tag_set(&old.tags) != tag_set(&new.tags), &|e| {
                e.tags.join(", ")
            }),
            (
                "headers",
                visible_headers(old) != visible_headers(new),
                &|e| {
                    let shown = visible_headers(e);
                    let shown: Vec<_> = shown.iter().map(|(n, v)| format!("{n}: {v}")).collect();
                    shown.join(", ")
                },
            ),
            (
                "credential_provider",
                old.credential_provider != new.credential_provider,
                &|e| self.provider_text(e.credential_provider.as_ref()),
            ),
            ("source", old.source != new.source, &|e| {
                self.source_text(e.source.as_ref())
            }),
        ];
        fields
            .into_iter()
            .filter(|(_, differs, _)| *differs)
            .map(|(field, _, show)| (field, show(old), show(new)))
            .collect()
    }

    fn provider_text(&self, provider: Option<&CredentialProvider>) -> String {
        let Some(provider) = provider else {
            return String::new();
        };
        let plugin = self.installed.iter().find(|p| p.id == provider.plugin_id);
        let flow = plugin
            .and_then(|p| p.credential_flows.iter().find(|f| f.id == provider.flow_id))
            .map_or(provider.flow_id.as_str(), |f| f.label.as_str());
        let plugin = plugin.map_or(provider.plugin_id.as_str(), |p| p.name.as_str());
        format!("{plugin} · {flow}")
    }

    fn source_text(&self, source: Option<&EnvironmentSourceRef>) -> String {
        let Some(source) = source else {
            return String::new();
        };
        let ours = source.plugin_id == self.plugin.id;
        let (plugin, label) = if ours {
            (&self.plugin.name, &self.source.label)
        } else {
            (&source.plugin_id, &source.source_id)
        };
        format!("{plugin} · {label} · {}", source.external_key)
    }
}

/// External keys that lose their name to another environment if everything is imported. An
/// environment offered for removal does not count: removing it frees its name.
fn name_conflicts(
    after: &[Environment],
    imported: &[(EnvironmentSourceDraft, Upsert)],
    removed: &[SourceDiffRemoved],
) -> Vec<String> {
    let ours: HashSet<&str> = imported
        .iter()
        .map(|(_, done)| after[done.index].id.as_str())
        .chain(removed.iter().map(|r| r.environment_id.as_str()))
        .collect();
    let mut taken: HashSet<&str> = after
        .iter()
        .filter(|e| !ours.contains(e.id.as_str()))
        .map(|e| e.name.as_str())
        .collect();
    // Whoever already has a name keeps it, then renamed environments, then new ones.
    let mut order: Vec<_> = imported.iter().collect();
    order.sort_by_key(|(draft, done)| match &done.before {
        Some(before) => u8::from(before.name != draft.name),
        None => 2,
    });
    order
        .into_iter()
        .filter(|(draft, _)| !taken.insert(draft.name.as_str()))
        .map(|(draft, _)| draft.external_key.clone())
        .collect()
}

impl Core {
    /// Apply ONLY the user-selected imports, updates, and optional removals from a source diff, all
    /// or nothing. Imported environments always enter as `WriteMode::ReadOnly` with no secrets.
    pub async fn apply_environment_source(
        &self,
        apply: EnvironmentSourceApply,
    ) -> Result<EnvironmentSourceApplyReport> {
        let plugin = self
            .allowed_plugin(&apply.plugin_id, PluginPermission::EnvironmentSources)
            .await?;
        let source = find_source(&plugin, &apply.source_id)?;
        let drafts = clean_import(apply.import, &plugin)?;

        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let installed = plugins_in(v)?;
        let sync = SourceSync {
            plugin: &plugin,
            source,
            installed: &installed,
        };
        let (report, touched) = v.update(|data| {
            let mut report = EnvironmentSourceApplyReport {
                created: 0,
                updated: 0,
                removed: 0,
            };
            let mut touched = Vec::new();
            // First, so a recreated environment can take the name of the one it replaces.
            for id in &apply.remove_ids {
                if data
                    .environment(id)
                    .is_ok_and(|env| sync.key_of(env).is_some())
                {
                    crate::environments::remove_environment(data, id)?;
                    touched.push(id.clone());
                    report.removed += 1;
                }
            }
            let mut imported = Vec::with_capacity(drafts.len());
            for draft in &drafts {
                let done = sync
                    .upsert(&mut data.environments, draft)
                    .map_err(|err| invalid(format!("{}: {err}", draft.name)))?;
                let id = data.environments[done.index].id.clone();
                if done.before.is_none() {
                    report.created += 1;
                } else {
                    report.updated += 1;
                    if done.retarget {
                        crate::environments::clear_environment_rules(data, &id);
                    }
                    if done.connection {
                        touched.push(id.clone());
                    }
                }
                imported.push(id);
            }
            for (id, draft) in imported.iter().zip(&drafts) {
                if data.check_environment_name(&draft.name, Some(id)).is_err() {
                    return Err(OdxError::validation_with_params(
                        "validation.environment.source_name_exists",
                        serde_json::json!({ "name": draft.name }),
                        format!("another environment is already named {}", draft.name),
                    ));
                }
            }
            data.touch(&touched, true);
            Ok((report, touched))
        })?;

        if !touched.is_empty() {
            self.environment_changed(s, &touched).await;
        }
        let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
        Ok(report)
    }
}
