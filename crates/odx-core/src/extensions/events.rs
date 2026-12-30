//! Events a plugin page emits (`odx.emit`): kept in a queue agents read with plugin_events and, when the
//! user gave the event a destination, handed to that program. The plugin only names the event and its
//! data; the program and its arguments are the user's, set in the window and never part of the plugin.
use super::*;
use std::{
    io::{Read, Seek, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Stdio},
};

const EVENT: &str = "event";
const EVENT_ROUTE: &str = "event_route";
pub const MAX_PLUGIN_EVENTS: usize = 10;
pub const MAX_EVENT_DATA: usize = 16 * 1024;
/// Events nobody marked as received: the newest ones of each plugin, for a few days.
pub const MAX_QUEUED_EVENTS: usize = 100;
const EVENT_DAYS: i64 = 7;
const MAX_ROUTE_ARGS: usize = 30;
const MAX_ROUTE_ARG: usize = 1000;
const MAX_EVENT_ERROR: u64 = 4 * 1024;
/// Programs started for events and still running.
pub(crate) const MAX_EVENT_PROGRAMS: usize = 8;

/// An event a plugin may emit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../apps/desktop/src/bindings/"))]
pub struct PluginEvent {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedEvent {
    pub id: String,
    pub plugin_id: String,
    pub event: String,
    pub data: Value,
    pub at: DateTime<Utc>,
    /// The plugin's `updated_at` when it emitted it.
    pub(crate) version: DateTime<Utc>,
}

/// Where the user sends an event: a program that gets it as JSON on its standard input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../apps/desktop/src/bindings/"))]
pub struct EventRoute {
    pub plugin_id: String,
    pub event: String,
    pub program: String,
    pub args: Vec<String>,
    /// The plugin version (`updated_at`) the user lets run it without asking; another one asks again.
    pub approved_version: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../apps/desktop/src/bindings/"))]
pub struct EmittedEvent {
    pub id: String,
    pub route: Option<EventRoute>,
    /// Whether the user has to confirm `route` before it runs.
    pub ask: bool,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../apps/desktop/src/bindings/"))]
pub struct PluginEventsView {
    pub queued: usize,
    pub routes: Vec<EventRoute>,
}

pub(super) fn clean_events(events: &[PluginEvent]) -> Result<Vec<PluginEvent>> {
    if events.len() > MAX_PLUGIN_EVENTS {
        return Err(invalid(format!(
            "a plugin emits up to {MAX_PLUGIN_EVENTS} events"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    events
        .iter()
        .map(|event| {
            let name = clean_name(&event.name, "event")?;
            if !seen.insert(name.clone()) {
                return Err(invalid(format!("event {name} is listed twice")));
            }
            Ok(PluginEvent {
                name,
                description: clean_text(
                    &event.description,
                    "event description",
                    MAX_DESCRIPTION,
                    false,
                )?,
            })
        })
        .collect()
}

fn changed() -> OdxError {
    OdxError::validation(
        "validation.event.changed",
        "the plugin or the event's destination changed; emit the event again",
    )
}

fn unusable_program() -> OdxError {
    OdxError::validation(
        "validation.event.program",
        "the program must be the absolute path of an executable file",
    )
}

fn route_id(plugin: &str, event: &str) -> String {
    format!("event_route:{plugin}:{event}")
}

/// Drops the events of `plugin` nobody received yet.
pub(super) fn drop_events(vault: &Vault, plugin: &str) -> Result<()> {
    crate::database::blocking(|| {
        vault.database.transaction(|tx| {
            tx.execute(
                "DELETE FROM extensions WHERE kind=?1 AND id LIKE ?2",
                rusqlite::params![EVENT, format!("event:{plugin}:%")],
            )?;
            Ok(())
        })
    })
}

/// Drops what the user set for a deleted `plugin`, and its events.
pub(super) fn drop_events_and_routes(tx: &rusqlite::Transaction<'_>, plugin: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM extensions WHERE (kind=?1 AND id LIKE ?2) OR (kind=?3 AND id LIKE ?4)",
        rusqlite::params![
            EVENT,
            format!("event:{plugin}:%"),
            EVENT_ROUTE,
            format!("event_route:{plugin}:%")
        ],
    )?;
    Ok(())
}

/// The queue, oldest first, without the events that got too old.
fn queued(vault: &Vault) -> Result<Vec<QueuedEvent>> {
    let oldest = vault.now() - chrono::Duration::days(EVENT_DAYS);
    let mut events: Vec<QueuedEvent> = list(vault, EVENT)?;
    events.retain(|e| e.at >= oldest);
    Ok(events)
}

fn enabled_plugin(vault: &Vault, id: &str) -> Result<Plugin> {
    plugins_in(vault)?
        .iter()
        .find(|p| p.id == id && p.enabled)
        .cloned()
        .ok_or_else(|| invalid("the plugin is turned off"))
}

/// Starts `route`'s program with `input` on its standard input, in its own process group so it outlives Odx.
/// Its errors go to a file with no name: a pipe would break the program when Odx closes.
fn start(route: &EventRoute, input: &[u8]) -> std::io::Result<(Child, std::fs::File)> {
    let path = std::env::temp_dir().join(format!("odx-event-{}", Uuid::new_v4()));
    let errors = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    let mut command = crate::host::host_command(&route.program);
    if let Some(home) = std::env::var_os("HOME") {
        command.current_dir(home);
    }
    let mut child = command
        .args(&route.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(errors.try_clone()?)
        .process_group(0)
        .spawn()?;
    // Fits the pipe's buffer, so it does not wait for the program; one that reads nothing closes it early.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    Ok((child, errors))
}

/// How the program ended: nothing on success, its exit code and first errors otherwise.
fn finished(mut child: Child, mut errors: std::fs::File) -> std::result::Result<(), String> {
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let mut text = Vec::new();
    let _ = errors.rewind();
    let _ = errors.take(MAX_EVENT_ERROR).read_to_end(&mut text);
    Err(format!("{status}\n{}", String::from_utf8_lossy(&text))
        .trim()
        .to_owned())
}

impl Core {
    /// Queues an event of a turned-on plugin. Its destination does not run here: the window asks first
    /// when `ask`, then calls `run_plugin_event`.
    pub async fn emit_plugin_event(
        &self,
        id: &str,
        name: &str,
        data: Value,
    ) -> Result<EmittedEvent> {
        let bytes = serde_json::to_vec(&data)?.len();
        if bytes > MAX_EVENT_DATA {
            return Err(invalid(format!(
                "an event's data is up to {MAX_EVENT_DATA} bytes of JSON, not {bytes}"
            )));
        }
        let (plugin, event, route) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let plugin = enabled_plugin(v, id)?;
            if !plugin.events.iter().any(|e| e.name == name) {
                return Err(invalid(format!("the plugin declares no event {name}")));
            }
            let event = QueuedEvent {
                id: Uuid::new_v4().to_string(),
                plugin_id: plugin.id.clone(),
                event: name.to_owned(),
                data,
                at: v.now(),
                version: plugin.updated_at,
            };
            put(
                v,
                EVENT,
                &format!("event:{}:{}", plugin.id, event.id),
                event.at,
                &serde_json::to_vec(&event)?,
            )?;
            let oldest = v.now() - chrono::Duration::days(EVENT_DAYS);
            crate::database::blocking(|| {
                v.database.transaction(|tx| {
                    tx.execute(
                        "DELETE FROM extensions WHERE kind=?1 AND (updated_at < ?2 OR (id LIKE ?3 AND rowid NOT IN
                         (SELECT rowid FROM extensions WHERE kind=?1 AND id LIKE ?3 ORDER BY rowid DESC LIMIT ?4)))",
                        rusqlite::params![EVENT, oldest.to_rfc3339(), format!("event:{}:%", plugin.id), MAX_QUEUED_EVENTS as i64],
                    )?;
                    Ok(())
                })
            })?;
            let route: Option<EventRoute> = get(v, EVENT_ROUTE, &route_id(&plugin.id, name))?;
            (plugin, event, route)
        };
        self.plugin_events_changed.notify_waiters();
        self.log_as(
            None,
            "",
            &format!("event:{name}"),
            AuditOutcome::Succeeded,
            AuditDetails::outside(&serde_json::json!({
                "plugin": plugin.name, "event": name, "id": event.id, "data": event.data,
            })),
        )
        .await?;
        Ok(EmittedEvent {
            ask: route
                .as_ref()
                .is_some_and(|r| r.approved_version != Some(plugin.updated_at)),
            id: event.id,
            route,
        })
    }

    /// The queued event `id`, its plugin and its destination, as long as they are the ones the user saw.
    async fn event_to_run(
        &self,
        id: &str,
        program: &str,
        args: &[String],
        remember: bool,
    ) -> Result<(QueuedEvent, Plugin, EventRoute)> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let event = queued(v)?
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(changed)?;
        let plugin = enabled_plugin(v, &event.plugin_id)?;
        let key = route_id(&plugin.id, &event.event);
        let mut route: EventRoute = get(v, EVENT_ROUTE, &key)?.ok_or_else(changed)?;
        if plugin.updated_at != event.version || route.program != program || route.args != args {
            return Err(changed());
        }
        if remember {
            route.approved_version = Some(plugin.updated_at);
            put(v, EVENT_ROUTE, &key, v.now(), &serde_json::to_vec(&route)?)?;
        }
        Ok((event, plugin, route))
    }

    /// Hands a queued event to its destination, which the user confirmed as `program` and `args` (or lets
    /// run without asking). Returns once the program started; how it ends goes to Activity. The event
    /// stays queued: only an agent marks it as received.
    pub async fn run_plugin_event(
        self: &Arc<Self>,
        id: &str,
        program: &str,
        args: &[String],
        remember: bool,
    ) -> Result<()> {
        let (event, plugin, route) = self.event_to_run(id, program, args, remember).await?;
        let operation = format!("event_program:{}", event.event);
        let mut audit = self
            .log_as(
                None,
                "",
                &operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "plugin": plugin.name, "event": event.id, "program": route.program, "args": route.args,
                })),
            )
            .await?;
        let input = serde_json::to_vec(&serde_json::json!({
            "id": event.id,
            "plugin": {"id": plugin.id, "name": plugin.name},
            "event": event.event,
            "at": event.at,
            "data": event.data,
        }))?;
        let started = match self.event_programs.clone().try_acquire_owned() {
            Ok(slot) => tokio::task::spawn_blocking(move || start(&route, &input))
                .await
                .map_err(|_| OdxError::Persistence)?
                .map(|child| (slot, child))
                .map_err(|_| unusable_program()),
            Err(_) => Err(OdxError::validation(
                "validation.event.busy",
                format!("{MAX_EVENT_PROGRAMS} programs of events are still running"),
            )),
        };
        let nowhere = crate::config::Environment::default();
        let (slot, (child, errors)) = match started {
            Ok(started) => started,
            Err(error) => {
                audit.finish_odx_error(&nowhere, &error);
                self.log_outcome_as(audit, None, "", &operation, AuditOutcome::Failed)
                    .await?;
                return Err(error);
            }
        };
        let core = self.clone();
        tokio::spawn(async move {
            let ended = tokio::task::spawn_blocking(move || finished(child, errors))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            drop(slot);
            let outcome = if ended.is_ok() {
                AuditOutcome::Succeeded
            } else {
                AuditOutcome::Failed
            };
            let done = serde_json::json!({"exit_code": 0});
            audit.finish(&nowhere, ended.map(|()| &done));
            let _ = core
                .log_outcome_as(audit, None, "", &operation, outcome)
                .await;
        });
        Ok(())
    }

    /// Records that the user did not let an event reach its destination; it stays queued for agents.
    pub async fn decline_plugin_event(&self, id: &str) -> Result<()> {
        let (event, plugin) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let event = queued(v)?
                .into_iter()
                .find(|e| e.id == id)
                .ok_or_else(changed)?;
            let plugin = enabled_plugin(v, &event.plugin_id)?;
            (event, plugin)
        };
        self.log_as(
            None,
            "",
            &format!("event_program:{}", event.event),
            AuditOutcome::Rejected,
            AuditDetails::outside(&serde_json::json!({"plugin": plugin.name, "event": event.id})),
        )
        .await?;
        Ok(())
    }

    pub async fn plugin_events_view(&self, id: &str) -> Result<PluginEventsView> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let mut routes: Vec<EventRoute> = list(v, EVENT_ROUTE)?;
        routes.retain(|r| r.plugin_id == id);
        Ok(PluginEventsView {
            queued: queued(v)?.iter().filter(|e| e.plugin_id == id).count(),
            routes,
        })
    }

    pub async fn clear_plugin_events(&self, id: &str) -> Result<()> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        match plugins_in(v)?.iter().find(|p| p.id == id) {
            Some(plugin) => drop_events(v, &plugin.id),
            None => Err(invalid(format!("plugin {id} not found"))),
        }
    }

    /// The user's decision, from the window only: the program an event goes to. It asks before it runs,
    /// also when it is saved again.
    pub async fn set_event_route(
        &self,
        id: &str,
        event: &str,
        program: &str,
        args: Vec<String>,
    ) -> Result<()> {
        let program = program.trim();
        let usable = Path::new(program).is_absolute()
            && std::fs::metadata(program)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        if !usable {
            return Err(unusable_program());
        }
        if args.len() > MAX_ROUTE_ARGS
            || args
                .iter()
                .any(|a| a.contains('\0') || a.chars().count() > MAX_ROUTE_ARG)
        {
            return Err(OdxError::validation(
                "validation.event.args",
                format!("up to {MAX_ROUTE_ARGS} arguments of {MAX_ROUTE_ARG} characters"),
            ));
        }
        let s = self.inner.lock().await;
        let v = s.vault()?;
        if !plugins_in(v)?
            .iter()
            .any(|p| p.id == id && p.events.iter().any(|e| e.name == event))
        {
            return Err(invalid(format!("the plugin declares no event {event}")));
        }
        let route = EventRoute {
            plugin_id: id.to_owned(),
            event: event.to_owned(),
            program: program.to_owned(),
            args,
            approved_version: None,
        };
        put(
            v,
            EVENT_ROUTE,
            &route_id(id, event),
            v.now(),
            &serde_json::to_vec(&route)?,
        )
    }

    pub async fn delete_event_route(&self, id: &str, event: &str) -> Result<()> {
        let s = self.inner.lock().await;
        delete(s.vault()?, EVENT_ROUTE, &route_id(id, event))?;
        Ok(())
    }

    /// The queue with the plugin of each event, for plugins that are on.
    pub(crate) async fn queued_plugin_events(&self) -> Result<Vec<(QueuedEvent, Plugin)>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugins = plugins_in(v)?;
        Ok(queued(v)?
            .into_iter()
            .filter_map(|event| {
                let plugin = plugins
                    .iter()
                    .find(|p| p.id == event.plugin_id && p.enabled)?;
                Some((event, plugin.clone()))
            })
            .collect())
    }

    pub(crate) async fn receive_plugin_events(&self, events: &[&QueuedEvent]) -> Result<()> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        for event in events {
            delete(v, EVENT, &format!("event:{}:{}", event.plugin_id, event.id))?;
        }
        Ok(())
    }
}
