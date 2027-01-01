//! Artifact and Text widget datasets, and the live queries an Artifact widget makes.
use super::*;

/// The datasets an Artifact or Text widget reads, each on one of the widget's environments.
#[derive(Clone, Copy)]
pub(in crate::dashboards) struct DatasetsQuery<'a> {
    pub(in crate::dashboards) envs: &'a [WidgetEnvironment],
    pub(in crate::dashboards) datasets: &'a [ArtifactDataset],
}

impl Core {
    /// One dataset (or live artifact query) as the artifact receives it, with its upstream time.
    pub(crate) async fn run_dataset(
        &self,
        environment_id: &str,
        ds: &ArtifactDataset,
        offset: u32,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
    ) -> std::result::Result<(Value, u64), String> {
        match ds.kind {
            ArtifactDatasetKind::SearchCount => {
                let expanded = expand_domain_placeholders(&ds.domain, today, now);
                let call = read_call_as(
                    environment_id,
                    &ds.model,
                    "search_count",
                    vec![expanded],
                    Map::new(),
                    client,
                );
                let res = if offset == 0 {
                    self.dashboard_read_call(call).await
                } else {
                    self.shell_call(call).await
                }
                .map_err(|e| e.message)?;
                Ok((res.data, res.upstream_ms))
            }
            ArtifactDatasetKind::SearchRead => {
                let t = self
                    .run_table_as(
                        environment_id,
                        &TableQuery {
                            model: &ds.model,
                            domain: &ds.domain,
                            fields: &ds.fields,
                            order: ds.order.as_deref(),
                            limit: ds.limit,
                            offset,
                        },
                        today,
                        now,
                        client,
                    )
                    .await?;
                Ok((
                    json!({ "rows": t.rows, "total_count": t.total_count }),
                    t.duration_ms,
                ))
            }
            ArtifactDatasetKind::ReadGroup => {
                let mut kwargs = Map::new();
                kwargs.insert(
                    "domain".into(),
                    expand_domain_placeholders(&ds.domain, today, now),
                );
                kwargs.insert("fields".into(), json!(ds.fields));
                kwargs.insert("groupby".into(), json!(ds.groupby));
                kwargs.insert("limit".into(), Value::from(ds.limit));
                if offset > 0 {
                    kwargs.insert("offset".into(), Value::from(offset));
                }
                kwargs.insert("lazy".into(), json!(false));
                if let Some(ord) = ds.order.as_deref() {
                    kwargs.insert("orderby".into(), Value::String(ord.to_owned()));
                }
                let call = read_call_as(
                    environment_id,
                    &ds.model,
                    "read_group",
                    Vec::new(),
                    kwargs,
                    client,
                );
                let res = if offset == 0 {
                    self.dashboard_read_call(call).await
                } else {
                    self.shell_call(call).await
                }
                .map_err(|e| e.message)?;
                Ok((res.data, res.upstream_ms))
            }
        }
    }

    /// Every dataset, concurrently, each on its own environment (the widget's first by default).
    pub(super) async fn run_artifact(
        &self,
        q: DatasetsQuery<'_>,
        html: &str,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
        pool: &tokio::sync::Semaphore,
    ) -> (RunOutcome, Vec<String>) {
        match self.run_datasets(q, today, now, client, pool).await {
            Ok((out, duration_ms, warnings)) => (
                Ok((
                    WidgetRunData::Artifact {
                        datasets: out,
                        html: html.to_owned(),
                    },
                    duration_ms,
                )),
                warnings,
            ),
            Err(e) => (Err(e), Vec::new()),
        }
    }

    /// Datasets by name, run concurrently (bounded by `pool`), tolerating partial failures.
    pub(in crate::dashboards) async fn run_datasets(
        &self,
        DatasetsQuery { envs, datasets }: DatasetsQuery<'_>,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
        pool: &tokio::sync::Semaphore,
    ) -> std::result::Result<(BTreeMap<String, Value>, u64, Vec<String>), String> {
        if datasets.is_empty() {
            return Ok((BTreeMap::new(), 0, Vec::new()));
        }
        let runs = datasets.iter().map(|ds| async move {
            let _slot = pool.acquire().await.ok();
            let env = match ds.environment_id.as_deref() {
                None => envs.first(),
                Some(id) => envs.iter().find(|e| e.id == id),
            }
            .ok_or_else(|| format!("{}: environment not available", ds.name))?;
            self.run_dataset(&env.id, ds, 0, today, now, client)
                .await
                .map_err(|e| format!("{}: {e}", ds.name))
        });
        let mut out = BTreeMap::new();
        let mut warnings = Vec::new();
        let mut duration_ms = 0u64;
        let mut succeeded = 0usize;
        for (ds, run) in datasets.iter().zip(join_all(runs.collect()).await) {
            match run {
                Ok((val, ms)) => {
                    succeeded += 1;
                    duration_ms = duration_ms.max(ms);
                    out.insert(ds.name.clone(), val);
                }
                Err(e) => {
                    warnings.push(e);
                    out.insert(ds.name.clone(), empty_dataset_value(ds.kind));
                }
            }
        }
        if succeeded == 0 {
            return Err(warnings.join("; "));
        }
        Ok((out, duration_ms, warnings))
    }

    /// A read an Artifact widget asks for while it runs (`odx.query`). Only models the widget
    /// declares (its datasets' or `allowed_models`) pass, read-only, on one of its environments.
    pub async fn artifact_query(
        &self,
        dashboard_id: &str,
        widget_id: &str,
        query: ArtifactQuery,
    ) -> Result<Value> {
        let env_id = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let widget = data
                .dashboards
                .iter()
                .find(|d| d.id == dashboard_id)
                .and_then(|d| d.widgets.iter().find(|w| w.id == widget_id))
                .ok_or_else(|| OdxError::Invalid("widget not found".into()))?;
            let WidgetSpec::Artifact {
                datasets,
                allowed_models,
                ..
            } = &widget.spec
            else {
                return Err(OdxError::Invalid("only artifact widgets can query".into()));
            };
            let model = query.model.trim();
            let allowed = allowed_models.iter().any(|m| m == model)
                || datasets.iter().any(|ds| ds.model == model);
            if !allowed {
                return Err(OdxError::Invalid(format!(
                    "model {model} is not allowed for this artifact; add it to allowed_models"
                )));
            }
            let names = environment_names(data);
            let target = match query
                .environment
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => widget.environment_ids.first(),
                Some(wanted) => widget.environment_ids.iter().find(|id| {
                    id.as_str() == wanted
                        || names
                            .get(*id)
                            .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                }),
            }
            .ok_or_else(|| {
                OdxError::Invalid(
                    "the environment is not one of this artifact's environment_ids".into(),
                )
            })?;
            data.environment(target)?.id.clone()
        };
        if query.offset > MAX_ARTIFACT_QUERY_OFFSET {
            return Err(OdxError::Invalid("offset is limited to 100000".into()));
        }
        let ds = ArtifactDataset {
            name: "query".into(),
            kind: query.kind,
            model: query.model.trim().to_owned(),
            domain: query.domain,
            fields: query.fields.iter().map(|f| f.trim().to_owned()).collect(),
            groupby: query.groupby.iter().map(|g| g.trim().to_owned()).collect(),
            order: query
                .order
                .map(|o| o.trim().to_owned())
                .filter(|o| !o.is_empty()),
            limit: query.limit,
            environment_id: None,
        };
        crate::dashboards::validate_dataset(&ds)?;
        self.run_dataset(
            &env_id,
            &ds,
            query.offset,
            chrono::Local::now().date_naive(),
            Utc::now(),
            None,
        )
        .await
        .map(|(value, _)| value)
        .map_err(OdxError::Invalid)
    }
}

pub(super) fn empty_dataset_value(kind: ArtifactDatasetKind) -> Value {
    match kind {
        ArtifactDatasetKind::SearchCount => json!(0),
        ArtifactDatasetKind::SearchRead => json!({ "rows": [], "total_count": 0 }),
        ArtifactDatasetKind::ReadGroup => json!([]),
    }
}
