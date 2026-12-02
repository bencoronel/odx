//! Dashboard pages and parameters. A parameter is a value the user picks in the filter bar (a month, an
//! option, records, text) that widget domains use through `{{param:id}}` placeholders.
use crate::error::{OdxError, Result};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const MAX_PAGES: usize = 20;
pub const MAX_PARAMS: usize = 15;
const MAX_OPTIONS: usize = 200;

/// A screen of a dashboard; widgets name the page they sit on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct DashboardPage {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ParamOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ParamKind {
    /// "YYYY-MM", the current month by default. Placeholders: `{{param:id}}`, `.start`, `.end`,
    /// `.next` (first day of the next month), `.year`, `.month` (1..12), `.mm` (01..12).
    Month,
    Select {
        options: Vec<ParamOption>,
        #[serde(default)]
        multiple: bool,
    },
    /// Records of a model, picked with a search; the value is an id (a list when multiple).
    Record {
        model: String,
        environment_id: String,
        #[serde(default = "super::empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        #[serde(default)]
        multiple: bool,
    },
    /// A day, "YYYY-MM-DD"; no filter until one is picked.
    Date,
    Text,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct DashboardParam {
    pub id: String,
    pub label: String,
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    pub kind: ParamKind,
}

fn valid_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 40
        && raw.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn invalid(msg: &'static str) -> OdxError {
    OdxError::validation("validation.dashboard.param_invalid", msg)
}

pub(crate) fn validate_pages(pages: &[DashboardPage]) -> Result<()> {
    if pages.len() > MAX_PAGES {
        return Err(invalid("a dashboard can have at most 20 pages"));
    }
    let mut seen = std::collections::HashSet::new();
    for p in pages {
        let title = p.title.trim();
        if !valid_id(p.id.trim()) || title.is_empty() || title.chars().count() > 60 {
            return Err(invalid(
                "a page needs a simple id and a title of 1 to 60 characters",
            ));
        }
        if !seen.insert(p.id.trim()) {
            return Err(invalid("page ids must be unique"));
        }
    }
    Ok(())
}

pub(crate) fn validate_params(params: &[DashboardParam]) -> Result<()> {
    if params.len() > MAX_PARAMS {
        return Err(invalid("a dashboard can have at most 15 parameters"));
    }
    let mut seen = std::collections::HashSet::new();
    for p in params {
        let label = p.label.trim();
        if !valid_id(p.id.trim()) || label.is_empty() || label.chars().count() > 60 {
            return Err(invalid(
                "a parameter needs a simple id and a label of 1 to 60 characters",
            ));
        }
        if !seen.insert(p.id.trim()) {
            return Err(invalid("parameter ids must be unique"));
        }
        match &p.kind {
            ParamKind::Select { options, .. }
                if options.is_empty() || options.len() > MAX_OPTIONS =>
            {
                return Err(invalid("a select parameter takes 1 to 200 options"));
            }
            ParamKind::Record {
                model,
                environment_id,
                domain,
                ..
            } => {
                if !crate::tools::args::valid_model(model.trim())
                    || environment_id.trim().is_empty()
                {
                    return Err(invalid(
                        "a record parameter needs a model and an environment",
                    ));
                }
                if !domain.is_array() {
                    return Err(invalid("a record parameter's domain must be a JSON array"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// What a domain value becomes once its placeholder is resolved.
enum Bound {
    Value(Value),
    /// No value picked: the condition holding it matches everything.
    Empty,
}

/// Parameter values for one run: the user's picks over each parameter's default.
#[derive(Debug, Clone, Default)]
pub(crate) struct ParamContext {
    values: BTreeMap<String, Value>,
    months: BTreeMap<String, NaiveDate>,
}

fn month_start(raw: &str) -> Option<NaiveDate> {
    let (y, m) = raw.trim().split_once('-')?;
    NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, 1)
}

fn shift(month: NaiveDate, delta: i32) -> NaiveDate {
    let index = month.year() * 12 + month.month0() as i32 + delta;
    NaiveDate::from_ymd_opt(index.div_euclid(12), index.rem_euclid(12) as u32 + 1, 1)
        .unwrap_or(month)
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

impl ParamContext {
    pub(crate) fn new(
        defs: &[DashboardParam],
        given: &BTreeMap<String, Value>,
        today: NaiveDate,
    ) -> Self {
        let mut ctx = Self::default();
        for def in defs {
            let picked = given.get(&def.id).filter(|v| !is_empty(v));
            match &def.kind {
                ParamKind::Month => {
                    let month = picked
                        .and_then(Value::as_str)
                        .and_then(month_start)
                        .unwrap_or_else(|| today.with_day(1).unwrap_or(today));
                    ctx.months.insert(def.id.clone(), month);
                }
                // Only a real day binds; anything else leaves the filter off.
                ParamKind::Date => {
                    if let Some(day) = picked
                        .and_then(Value::as_str)
                        .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok())
                    {
                        ctx.values
                            .insert(def.id.clone(), json!(day.format("%Y-%m-%d").to_string()));
                    }
                }
                _ => {
                    if let Some(v) = picked {
                        ctx.values.insert(def.id.clone(), v.clone());
                    }
                }
            }
        }
        ctx
    }

    /// The same values with one month parameter moved by `delta` months (for comparisons).
    pub(crate) fn shifted(&self, id: &str, delta: i32) -> Option<Self> {
        let month = *self.months.get(id)?;
        let mut next = self.clone();
        next.months.insert(id.to_owned(), shift(month, delta));
        Some(next)
    }

    /// The value of `id` or `id.attr`.
    fn lookup(&self, reference: &str) -> Bound {
        let (id, attr) = reference.split_once('.').unwrap_or((reference, ""));
        if let Some(month) = self.months.get(id) {
            let end = shift(*month, 1).pred_opt().unwrap_or(*month);
            return Bound::Value(match attr {
                "" => json!(month.format("%Y-%m").to_string()),
                "start" => json!(month.format("%Y-%m-%d").to_string()),
                "end" => json!(end.format("%Y-%m-%d").to_string()),
                "next" => json!(shift(*month, 1).format("%Y-%m-%d").to_string()),
                "prev" => json!(shift(*month, -1).format("%Y-%m").to_string()),
                "year" => json!(month.year()),
                "month" => json!(month.month().to_string()),
                "mm" => json!(month.format("%m").to_string()),
                _ => return Bound::Empty,
            });
        }
        match self.values.get(id) {
            Some(v) if attr.is_empty() => Bound::Value(v.clone()),
            _ => Bound::Empty,
        }
    }

    /// Resolves the placeholders in one string: a string that is only a placeholder takes the value's
    /// own type (a list for a multiple pick); an embedded one is replaced by its text.
    fn bind_str(&self, s: &str) -> Bound {
        let trimmed = s.trim();
        if let Some(inner) = trimmed
            .strip_prefix("{{param:")
            .and_then(|r| r.strip_suffix("}}"))
            && !inner.contains("{{")
        {
            return self.lookup(inner.trim());
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(start) = rest.find("{{param:") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 8..];
            let Some(end) = after.find("}}") else {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            };
            match self.lookup(after[..end].trim()) {
                Bound::Value(v) => out.push_str(&text_of(&v)),
                Bound::Empty => return Bound::Empty,
            }
            rest = &after[end + 2..];
        }
        out.push_str(rest);
        Bound::Value(Value::String(out))
    }

    /// Text with its placeholders resolved; an unpicked parameter reads as "".
    pub(crate) fn render_text(&self, s: &str) -> String {
        if !s.contains("{{param:") {
            return s.to_owned();
        }
        match self.bind_str(s) {
            Bound::Value(v) => text_of(&v),
            Bound::Empty => String::new(),
        }
    }

    /// A domain with its placeholders resolved. A condition whose parameter has no value becomes
    /// an always-true leaf on `id`, so prefix operators keep their arity (some read_group overrides,
    /// such as project.task's, reject Odoo's literal `(1, "=", 1)`).
    pub(crate) fn bind_domain(&self, domain: &Value) -> Value {
        let Some(items) = domain.as_array() else {
            return domain.clone();
        };
        Value::Array(
            items
                .iter()
                .map(|item| match item.as_array() {
                    Some(leaf)
                        if leaf.len() == 3
                            && leaf[2].as_str().is_some_and(|s| s.contains("{{param:")) =>
                    {
                        match self.bind_str(leaf[2].as_str().unwrap_or_default()) {
                            Bound::Value(v) => json!([leaf[0], leaf[1], v]),
                            Bound::Empty => json!(["id", "!=", false]),
                        }
                    }
                    _ => item.clone(),
                })
                .collect(),
        )
    }
}

pub(crate) fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(items) => items.iter().map(text_of).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs() -> Vec<DashboardParam> {
        serde_json::from_value(json!([
            {"id": "mes", "label": "Mes", "kind": "month"},
            {"id": "user", "label": "Persona", "kind": "record", "model": "res.users",
             "environment_id": "e1", "multiple": true},
            {"id": "q", "label": "Buscar", "kind": "text"}
        ]))
        .unwrap()
    }

    #[test]
    fn domains_take_parameter_values_and_drop_unpicked_ones() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let given = BTreeMap::from([("user".to_owned(), json!([7, 9]))]);
        let ctx = ParamContext::new(&defs(), &given, today);
        let domain = json!([
            "|",
            ["date", ">=", "{{param:mes.start}}"],
            ["date", "<", "{{param:mes.next}}"],
            ["user_id", "in", "{{param:user}}"],
            ["name", "ilike", "{{param:q}}"],
            ["month", "=", "{{param:mes.month}}"],
            ["year", "=", "{{param:mes.year}}"]
        ]);
        assert_eq!(
            ctx.bind_domain(&domain),
            json!([
                "|",
                ["date", ">=", "2026-12-01"],
                ["date", "<", "2027-01-01"],
                ["user_id", "in", [7, 9]],
                ["id", "!=", false],
                ["month", "=", "12"],
                ["year", "=", 2026]
            ])
        );
        let prev = ctx.shifted("mes", -1).unwrap();
        assert_eq!(
            prev.render_text("{{param:mes}} hasta {{param:mes.end}}"),
            "2026-11 hasta 2026-11-30"
        );
    }

    #[test]
    fn pages_and_params_are_validated() {
        assert!(validate_params(&defs()).is_ok());
        let dup: Vec<DashboardParam> = serde_json::from_value(json!([
            {"id": "a", "label": "A", "kind": "text"}, {"id": "a", "label": "B", "kind": "text"}
        ]))
        .unwrap();
        assert!(validate_params(&dup).is_err());
        let no_env: Result<Vec<DashboardParam>, _> = serde_json::from_value(json!([
            {"id": "u", "label": "U", "kind": "record", "model": "res.users", "environment_id": ""}
        ]));
        assert!(validate_params(&no_env.unwrap()).is_err());
        assert!(
            validate_pages(&[DashboardPage {
                id: "1x".into(),
                title: "T".into()
            }])
            .is_err()
        );
    }

    #[test]
    fn date_params_bind_only_real_days() {
        let defs: Vec<DashboardParam> =
            serde_json::from_value(json!([{"id": "dia", "label": "Día", "kind": "date"}])).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let domain = json!([["date", "=", "{{param:dia}}"]]);
        let picked = ParamContext::new(
            &defs,
            &BTreeMap::from([("dia".to_owned(), json!("2026-11-30"))]),
            today,
        );
        assert_eq!(
            picked.bind_domain(&domain),
            json!([["date", "=", "2026-11-30"]])
        );
        let junk = ParamContext::new(
            &defs,
            &BTreeMap::from([("dia".to_owned(), json!("30/11/2026"))]),
            today,
        );
        assert_eq!(junk.bind_domain(&domain), json!([["id", "!=", false]]));
    }
}
