//! Merging one widget's runs on several environments into one result.
use super::*;

/// Marks one environment's data so merged results stay attributable.
pub(super) fn tag_environment(
    data: WidgetRunData,
    env: &str,
    compare: bool,
    by_environment: bool,
) -> WidgetRunData {
    match data {
        WidgetRunData::Kpi { mut values } => {
            for v in &mut values {
                v.environment = env.to_owned();
            }
            WidgetRunData::Kpi { values }
        }
        WidgetRunData::Table {
            mut rows,
            total_count,
            columns,
            totals,
        } if compare => {
            for row in &mut rows {
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("_environment".into(), Value::String(env.to_owned()));
                }
            }
            WidgetRunData::Table {
                rows,
                total_count,
                columns,
                totals,
            }
        }
        WidgetRunData::Chart {
            mut points,
            total_count,
        } => {
            for p in &mut points {
                if by_environment {
                    p.label = env.to_owned();
                } else if compare {
                    p.series = Some(match p.series.take() {
                        Some(series) => format!("{env} · {series}"),
                        None => env.to_owned(),
                    });
                }
            }
            WidgetRunData::Chart {
                points,
                total_count,
            }
        }
        other => other,
    }
}

/// Folds per-environment runs into one result; environments that failed while others answered
/// become warnings.
pub(super) fn merge_runs(
    spec: &WidgetSpec,
    envs: &[WidgetEnvironment],
    runs: Vec<RunOutcome>,
) -> (RunOutcome, Vec<String>) {
    let compare = envs.len() > 1;
    let by_environment =
        matches!(spec, WidgetSpec::Chart { groupby, .. } if groupby.trim().is_empty());
    let mut errors = Vec::new();
    let mut merged: Option<WidgetRunData> = None;
    let mut duration_ms = 0u64;
    let mut totals_incomplete = false;
    for (env, run) in envs.iter().zip(runs) {
        let (data, ms) = match run {
            Ok(ok) => ok,
            Err(e) if compare => {
                errors.push(format!("{}: {e}", env.name));
                continue;
            }
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        // The environments ran concurrently.
        duration_ms = duration_ms.max(ms);
        let data = tag_environment(data, &env.name, compare, by_environment);
        merged = Some(match (merged, data) {
            (None, data) => data,
            (Some(WidgetRunData::Kpi { mut values }), WidgetRunData::Kpi { values: more }) => {
                values.extend(more);
                WidgetRunData::Kpi { values }
            }
            (
                Some(WidgetRunData::Table {
                    mut rows,
                    total_count,
                    columns,
                    totals,
                }),
                WidgetRunData::Table {
                    rows: more,
                    total_count: more_count,
                    columns: more_columns,
                    totals: more_totals,
                },
            ) => {
                rows.extend(more);
                // Totals add up across environments; if any environment failed to compute totals,
                // omit combined totals rather than presenting partial totals as the whole.
                let totals = match (totals, more_totals) {
                    (Some(mut a), Some(b)) if !totals_incomplete => {
                        a.retain(|k, _| b.contains_key(k));
                        for (k, v) in &mut a {
                            *v += b[k];
                        }
                        (!a.is_empty()).then_some(a)
                    }
                    (Some(_), None) | (None, Some(_)) => {
                        totals_incomplete = true;
                        None
                    }
                    _ => None,
                };
                WidgetRunData::Table {
                    rows,
                    total_count: total_count.saturating_add(more_count),
                    columns: if columns.is_empty() {
                        more_columns
                    } else {
                        columns
                    },
                    totals,
                }
            }
            (
                Some(WidgetRunData::Chart {
                    mut points,
                    total_count,
                }),
                WidgetRunData::Chart {
                    points: more,
                    total_count: more_count,
                },
            ) => {
                points.extend(more);
                WidgetRunData::Chart {
                    points,
                    total_count: total_count.saturating_add(more_count),
                }
            }
            (Some(prev), _) => prev,
        });
    }
    if totals_incomplete {
        errors.push("totals omitted: could not compute totals for all environments".into());
    }
    if let Some(WidgetRunData::Table { totals, .. }) = &mut merged
        && !errors.is_empty()
        && compare
        && totals.is_some()
    {
        *totals = None;
    }
    match merged {
        Some(data) => (Ok((data, duration_ms)), errors),
        None => (Err(errors.join("; ")), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_runs_omits_incomplete_multi_env_table_totals_with_warning() {
        let envs = vec![
            WidgetEnvironment {
                id: "e1".into(),
                name: "A".into(),
            },
            WidgetEnvironment {
                id: "e2".into(),
                name: "B".into(),
            },
        ];
        let spec = WidgetSpec::Table {
            model: "sale.order".into(),
            domain: json!([]),
            fields: vec!["name".into(), "amount".into()],
            order: None,
            limit: 50,
            columns: vec![],
            totals: true,
        };
        let ok_with_totals = |amt: f64| {
            Ok((
                WidgetRunData::Table {
                    rows: vec![json!({"id": 1, "name": "SO1", "amount": amt})],
                    total_count: 1,
                    columns: vec![],
                    totals: Some(BTreeMap::from([("amount".into(), amt)])),
                },
                5,
            ))
        };
        let ok_no_totals = Ok((
            WidgetRunData::Table {
                rows: vec![json!({"id": 2, "name": "SO2", "amount": 20.0})],
                total_count: 1,
                columns: vec![],
                totals: None,
            },
            5,
        ));

        // Both compute totals -> combined sum.
        let (res, warnings) = merge_runs(
            &spec,
            &envs,
            vec![ok_with_totals(10.0), ok_with_totals(20.0)],
        );
        assert!(warnings.is_empty());
        let (WidgetRunData::Table { totals, .. }, _) = res.unwrap() else {
            panic!()
        };
        assert_eq!(totals, Some(BTreeMap::from([("amount".into(), 30.0)])));

        // One env omits totals -> combined totals omitted + warning.
        let (res, warnings) = merge_runs(&spec, &envs, vec![ok_with_totals(10.0), ok_no_totals]);
        assert!(!warnings.is_empty());
        let (WidgetRunData::Table { totals, .. }, _) = res.unwrap() else {
            panic!()
        };
        assert_eq!(totals, None);

        // One env errors -> combined totals omitted.
        let (res, warnings) = merge_runs(
            &spec,
            &envs,
            vec![ok_with_totals(10.0), Err("upstream error".into())],
        );
        assert_eq!(warnings, ["B: upstream error"]);
        let (WidgetRunData::Table { totals, .. }, _) = res.unwrap() else {
            panic!()
        };
        assert_eq!(totals, None);
    }
}
