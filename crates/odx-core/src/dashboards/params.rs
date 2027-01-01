//! Dashboard pages and parameters. A parameter is a value the user picks in the filter bar (a month, an
//! option, records, text) that widget domains use through `{{param:id}}` placeholders.
use crate::error::{OdxError, Result};
use chrono::{DateTime, Datelike, Days, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const MAX_PAGES: usize = 20;
pub const MAX_PARAMS: usize = 15;
pub(crate) const MAX_OPTIONS: usize = 200;
/// Letters, digits, `_` or `-` of a page or parameter id.
pub(crate) const MAX_PARAM_ID: usize = 40;
/// Characters of a page title or a parameter label.
pub(crate) const MAX_PARAM_LABEL: usize = 60;
/// Characters of a select option's value, and of its label.
pub(crate) const MAX_OPTION_TEXT: usize = 120;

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
    /// A span of days. The value is a preset name (see `DATE_PRESETS`) or `{"from": "YYYY-MM-DD",
    /// "to": "YYYY-MM-DD"}`, both days included. Placeholders: `.from`, `.to` (last day), `.next` (the
    /// day after `to`, for `<`) and `{{param:id}}` ("from..to"). No filter until picked, unless
    /// `default_preset` names one.
    DateRange {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        default_preset: Option<String>,
    },
    Text,
}

/// Presets of a date range parameter, resolved on the local date. Weeks start on Monday; `this_*`
/// periods are whole (they may end after today), `ytd` and `last_*_days` end today.
pub const DATE_PRESETS: &[&str] = &[
    "today",
    "this_week",
    "this_month",
    "this_quarter",
    "ytd",
    "last_7_days",
    "last_30_days",
    "previous_month",
    "previous_quarter",
    "previous_year",
];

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
        && raw.len() <= MAX_PARAM_ID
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
        if !valid_id(p.id.trim()) || title.is_empty() || title.chars().count() > MAX_PARAM_LABEL {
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
        if !valid_id(p.id.trim()) || label.is_empty() || label.chars().count() > MAX_PARAM_LABEL {
            return Err(invalid(
                "a parameter needs a simple id and a label of 1 to 60 characters",
            ));
        }
        if !seen.insert(p.id.trim()) {
            return Err(invalid("parameter ids must be unique"));
        }
        match &p.kind {
            ParamKind::Select { options, .. } => {
                if options.is_empty() || options.len() > MAX_OPTIONS {
                    return Err(invalid("a select parameter takes 1 to 200 options"));
                }
                for opt in options {
                    let val = opt.value.trim();
                    let lbl = opt.label.trim();
                    if val.is_empty()
                        || val.chars().count() > MAX_OPTION_TEXT
                        || lbl.is_empty()
                        || lbl.chars().count() > MAX_OPTION_TEXT
                    {
                        return Err(invalid(
                            "each select option needs a value and label of 1 to 120 characters",
                        ));
                    }
                }
            }
            ParamKind::DateRange {
                default_preset: Some(preset),
            } if !DATE_PRESETS.contains(&preset.as_str()) => {
                return Err(invalid(
                    "default_preset must be one of today, this_week, this_month, this_quarter, ytd, last_7_days, last_30_days, previous_month, previous_quarter, previous_year",
                ));
            }
            // An exported dashboard blanks the environment: the filter stays off until one is set.
            ParamKind::Record { model, domain, .. } => {
                if !crate::odoo::vocabulary::valid_model(model.trim()) {
                    return Err(invalid("a record parameter needs a model"));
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
    today: Option<NaiveDate>,
    values: BTreeMap<String, Value>,
    months: BTreeMap<String, NaiveDate>,
    /// Date ranges, both days included.
    ranges: BTreeMap<String, (NaiveDate, NaiveDate)>,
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

fn day(v: Option<&Value>) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(v?.as_str()?.trim(), "%Y-%m-%d").ok()
}

/// The first and last day of a preset on `today`.
pub(crate) fn preset_range(preset: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let month = today.with_day(1)?;
    let quarter = shift(month, -((month.month0() % 3) as i32));
    let last = |start: NaiveDate, months: i32| shift(start, months).pred_opt();
    let back = |days: u64| today.checked_sub_days(Days::new(days));
    Some(match preset {
        "today" => (today, today),
        "this_week" => {
            let monday = back(u64::from(today.weekday().num_days_from_monday()))?;
            (monday, monday.checked_add_days(Days::new(6))?)
        }
        "this_month" => (month, last(month, 1)?),
        "this_quarter" => (quarter, last(quarter, 3)?),
        "ytd" => (today.with_ordinal(1)?, today),
        "last_7_days" => (back(6)?, today),
        "last_30_days" => (back(29)?, today),
        "previous_month" => (shift(month, -1), month.pred_opt()?),
        "previous_quarter" => (shift(quarter, -3), quarter.pred_opt()?),
        "previous_year" => {
            let jan = today.with_ordinal(1)?;
            (shift(jan, -12), jan.pred_opt()?)
        }
        _ => return None,
    })
}

/// A range picked as a preset name or `{from, to}`.
fn picked_range(v: &Value, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    match v {
        Value::String(preset) => preset_range(preset.trim(), today),
        Value::Object(o) => {
            let (from, to) = (day(o.get("from"))?, day(o.get("to"))?);
            (from <= to).then_some((from, to))
        }
        _ => None,
    }
}

/// The period of the same length just before: as many whole months when the range is whole months,
/// otherwise as many days.
fn previous_range((from, to): (NaiveDate, NaiveDate)) -> Option<(NaiveDate, NaiveDate)> {
    let before = from.pred_opt()?;
    if from.day() == 1 && to.succ_opt()?.day() == 1 {
        let months = (to.year() - from.year()) * 12 + to.month() as i32 - from.month() as i32 + 1;
        return Some((shift(from, -months), before));
    }
    let days = u64::try_from((to - from).num_days()).ok()?;
    Some((before.checked_sub_days(Days::new(days))?, before))
}

/// Extracts parameter ids from `{{param:id}}` or `{{param:id.attr}}` placeholders in `s`.
fn collect_template_param_refs(s: &str, out: &mut Vec<String>) {
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let inner = after[..end].trim();
        let param_ref = inner.strip_prefix("param:").or_else(|| {
            inner
                .strip_prefix("#if ")
                .map(str::trim)
                .and_then(|s| s.strip_prefix("param:"))
        });
        if let Some(reference) = param_ref {
            let id = reference
                .trim()
                .split('.')
                .next()
                .unwrap_or_default()
                .trim();
            if !id.is_empty() {
                out.push(id.to_owned());
            }
        }
        rest = &after[end + 2..];
    }
}

fn collect_domain_params(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => collect_template_param_refs(s, out),
        Value::Array(items) => {
            for item in items {
                collect_domain_params(item, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_domain_params(v, out);
            }
        }
        _ => {}
    }
}

fn collect_text_template_params(
    template: &str,
    datasets: &[super::ArtifactDataset],
    out: &mut Vec<String>,
) {
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let inner = after[..end].trim();
        if let Some(expr_src) = inner.strip_prefix('=') {
            if let Ok(expr) = super::expr::Expr::parse(expr_src.trim()) {
                for field in expr.referenced_fields() {
                    let base = field.split('.').next().unwrap_or(&field);
                    if !datasets.iter().any(|ds| ds.name == base) {
                        out.push(base.to_owned());
                    }
                }
            }
        } else {
            let tag = format!("{{{{{inner}}}}}");
            collect_template_param_refs(&tag, out);
        }
        rest = &after[end + 2..];
    }
}

/// Ids of the parameters a widget uses: placeholders in structured fields, template expressions,
/// and KPI comparisons (ignoring markdown prose and artifact HTML).
pub(crate) fn used_params(spec: &super::WidgetSpec, defs: &[DashboardParam]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    match spec {
        super::WidgetSpec::Kpi {
            domain,
            compare_param,
            ..
        } => {
            collect_domain_params(domain, &mut found);
            if let Some(p) = compare_param {
                found.push(p.trim().to_owned());
            }
        }
        super::WidgetSpec::Table { domain, .. }
        | super::WidgetSpec::Chart { domain, .. }
        | super::WidgetSpec::Pivot { domain, .. } => {
            collect_domain_params(domain, &mut found);
        }
        super::WidgetSpec::Text { template, datasets } => {
            for ds in datasets {
                collect_domain_params(&ds.domain, &mut found);
            }
            collect_text_template_params(template, datasets, &mut found);
        }
        super::WidgetSpec::Artifact { datasets, .. } => {
            for ds in datasets {
                collect_domain_params(&ds.domain, &mut found);
            }
        }
        super::WidgetSpec::Markdown { .. } => {}
    }
    defs.iter()
        .filter(|d| found.iter().any(|f| f == &d.id))
        .map(|d| d.id.clone())
        .collect()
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
        let mut ctx = Self {
            today: Some(today),
            ..Self::default()
        };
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
                ParamKind::DateRange { default_preset } => {
                    let range = match picked {
                        Some(v) => picked_range(v, today),
                        None => default_preset
                            .as_deref()
                            .and_then(|p| preset_range(p, today)),
                    };
                    if let Some(range) = range {
                        ctx.ranges.insert(def.id.clone(), range);
                    }
                }
                // Ids picked without an environment mean nothing: the filter stays off.
                ParamKind::Record { environment_id, .. } if environment_id.trim().is_empty() => {}
                _ => {
                    if let Some(v) = picked {
                        ctx.values.insert(def.id.clone(), v.clone());
                    }
                }
            }
        }
        ctx
    }

    pub(crate) fn today(&self) -> NaiveDate {
        self.today
            .unwrap_or_else(|| chrono::Local::now().date_naive())
    }

    pub(crate) fn value(&self, reference: &str) -> Option<Value> {
        match self.lookup(reference) {
            Bound::Value(v) => Some(v),
            Bound::Empty => None,
        }
    }

    /// The same values with a month parameter on the month before, or a date range on the period
    /// before (for comparisons).
    pub(crate) fn previous(&self, id: &str) -> Option<Self> {
        let mut next = self.clone();
        if let Some(month) = self.months.get(id) {
            next.months.insert(id.to_owned(), shift(*month, -1));
        } else {
            let range = previous_range(*self.ranges.get(id)?)?;
            next.ranges.insert(id.to_owned(), range);
        }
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
        if let Some((from, to)) = self.ranges.get(id) {
            let ymd = |d: &NaiveDate| json!(d.format("%Y-%m-%d").to_string());
            return match attr {
                "" => Bound::Value(json!(format!("{from}..{to}"))),
                "from" => Bound::Value(ymd(from)),
                "to" => Bound::Value(ymd(to)),
                "next" => to
                    .succ_opt()
                    .map_or(Bound::Empty, |d| Bound::Value(ymd(&d))),
                _ => Bound::Empty,
            };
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
                Bound::Value(v) => out.push_str(&super::expr::text(&v)),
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
            Bound::Value(v) => super::expr::text(&v),
            Bound::Empty => String::new(),
        }
    }

    /// A domain with its placeholders resolved. A condition whose parameter has no value is dropped,
    /// and the `&`, `|` and `!` holding it with it, so it is neutral wherever it sits (a `true` leaf
    /// would flip under `!` and swallow a `|`).
    pub(crate) fn bind_domain(&self, domain: &Value) -> Value {
        let Some(items) = domain.as_array() else {
            return domain.clone();
        };
        let mut rest = items.iter();
        let mut out = Vec::with_capacity(items.len());
        while rest.len() > 0 {
            match self.bind_term(&mut rest) {
                Some(Some(term)) => out.extend(term),
                Some(None) => {}
                // A malformed domain goes upstream as it is, for Odoo to reject.
                None => return domain.clone(),
            }
        }
        Value::Array(out)
    }

    /// The next term of a prefix domain, bound: `None` when the domain ends early, `Some(None)`
    /// when every condition in it was dropped.
    fn bind_term(&self, rest: &mut std::slice::Iter<'_, Value>) -> Option<Option<Vec<Value>>> {
        let item = rest.next()?;
        let arity = match item.as_str() {
            Some("&" | "|") => 2,
            Some("!") => 1,
            _ => {
                return Some(match item.as_array() {
                    Some(leaf)
                        if leaf.len() == 3
                            && leaf[2].as_str().is_some_and(|s| s.contains("{{param:")) =>
                    {
                        match self.bind_str(leaf[2].as_str().unwrap_or_default()) {
                            Bound::Value(v) => Some(vec![json!([leaf[0], leaf[1], v])]),
                            Bound::Empty => None,
                        }
                    }
                    _ => Some(vec![item.clone()]),
                });
            }
        };
        let mut kept = Vec::new();
        for _ in 0..arity {
            if let Some(term) = self.bind_term(rest)? {
                kept.push(term);
            }
        }
        Some(match kept.len() {
            0 => None,
            n if n < arity => kept.pop(),
            _ => Some(
                std::iter::once(item.clone())
                    .chain(kept.into_iter().flatten())
                    .collect(),
            ),
        })
    }
}

/// Replace `{{today}}` and `{{days_ago:N}}` against `today` inside domain strings, and `{{now}}` and
/// `{{hours_ago:N}}` against `now`, in UTC as Odoo stores datetimes. Tools pass the UTC day; dashboards
/// the local one, as `ParamContext`, `Expr::eval` and `Template::render` use.
pub(crate) fn expand_domain_placeholders(
    value: &Value,
    today: NaiveDate,
    now: DateTime<Utc>,
) -> Value {
    match value {
        Value::String(s) => Value::String(expand_string(s, today, now)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| expand_domain_placeholders(v, today, now))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), expand_domain_placeholders(v, today, now)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn expand_string(input: &str, today: NaiveDate, now: DateTime<Utc>) -> String {
    if !input.contains("{{") {
        return input.to_owned();
    }
    let mut out = input
        .replace("{{today}}", &today.format("%Y-%m-%d").to_string())
        .replace("{{now}}", &now.format("%Y-%m-%d %H:%M:%S").to_string());
    // Expand {{days_ago:N}} and {{hours_ago:N}}
    for prefix in ["{{days_ago:", "{{hours_ago:"] {
        while let Some(start) = out.find(prefix) {
            let rest = &out[start + prefix.len()..];
            let Some(end) = rest.find("}}") else {
                break;
            };
            let raw_n = rest[..end].trim();
            let Ok(n) = raw_n.parse::<i64>() else {
                break;
            };
            let clamped = n.clamp(0, 3650);
            let formatted = if prefix == "{{days_ago:" {
                (today - Duration::days(clamped))
                    .format("%Y-%m-%d")
                    .to_string()
            } else {
                (now - Duration::hours(clamped))
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            };
            out.replace_range(start..start + prefix.len() + end + 2, &formatted);
        }
    }
    out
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
                ["month", "=", "12"],
                ["year", "=", 2026]
            ])
        );
        // An unpicked condition is neutral under | and ! too: it goes, with the operators holding it.
        let q = |d: Value| ctx.bind_domain(&d);
        assert_eq!(
            q(json!([
                "|",
                ["name", "ilike", "{{param:q}}"],
                ["a", "=", 1]
            ])),
            json!([["a", "=", 1]])
        );
        assert_eq!(
            q(json!([
                "!",
                ["name", "ilike", "{{param:q}}"],
                ["a", "=", 1]
            ])),
            json!([["a", "=", 1]])
        );
        assert_eq!(
            q(json!([
                "&",
                "!",
                ["name", "=", "{{param:q}}"],
                "|",
                ["a", "=", 1],
                ["b", "=", "{{param:q}}"]
            ])),
            json!([["a", "=", 1]])
        );
        assert_eq!(
            q(json!([
                "!",
                "|",
                ["a", "=", 1],
                ["user_id", "in", "{{param:user}}"]
            ])),
            json!(["!", "|", ["a", "=", 1], ["user_id", "in", [7, 9]]])
        );
        assert_eq!(
            q(json!(["|", ["a", "=", 1]])),
            json!(["|", ["a", "=", 1]]),
            "malformed stays"
        );
        let prev = ctx.previous("mes").unwrap();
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
        let no_env = no_env.unwrap();
        assert!(
            validate_params(&no_env).is_ok(),
            "an imported record parameter has no environment"
        );
        let ctx = ParamContext::new(
            &no_env,
            &BTreeMap::from([("u".into(), json!(7))]),
            NaiveDate::default(),
        );
        assert_eq!(ctx.value("u"), None, "and filters nothing");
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
        assert_eq!(junk.bind_domain(&domain), json!([]));
    }

    #[test]
    fn date_ranges_resolve_presets_and_compare_with_the_period_before() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(); // a Wednesday
        let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let r = |p: &str| preset_range(p, today).unwrap();
        assert_eq!(r("this_week"), (d("2026-11-30"), d("2026-12-06")));
        assert_eq!(r("this_quarter"), (d("2026-10-01"), d("2026-12-31")));
        assert_eq!(r("ytd"), (d("2026-01-01"), today));
        assert_eq!(r("last_7_days"), (d("2026-11-26"), today));
        assert_eq!(r("previous_month"), (d("2026-11-01"), d("2026-11-30")));
        assert_eq!(r("previous_quarter"), (d("2026-07-01"), d("2026-09-30")));
        assert_eq!(r("previous_year"), (d("2025-01-01"), d("2025-12-31")));
        assert!(
            DATE_PRESETS
                .iter()
                .all(|p| preset_range(p, today).is_some())
        );
        // Whole months compare with as many months before; other spans with as many days.
        assert_eq!(
            previous_range(r("this_quarter")),
            Some((d("2026-07-01"), d("2026-09-30")))
        );
        assert_eq!(
            previous_range(r("this_week")),
            Some((d("2026-11-23"), d("2026-11-29")))
        );
        let defs: Vec<DashboardParam> = serde_json::from_value(json!([
            {"id": "p", "label": "P", "kind": "date_range", "default_preset": "this_month"},
            {"id": "q", "label": "Q", "kind": "date_range"}
        ]))
        .unwrap();
        assert!(validate_params(&defs).is_ok());
        let given = BTreeMap::from([(
            "q".to_owned(),
            json!({"from": "2026-11-10", "to": "2026-11-19"}),
        )]);
        let ctx = ParamContext::new(&defs, &given, today);
        let domain = json!([
            ["date", ">=", "{{param:p.from}}"],
            ["date", "<", "{{param:p.next}}"],
            ["date", "<=", "{{param:q.to}}"]
        ]);
        assert_eq!(
            ctx.bind_domain(&domain),
            json!([
                ["date", ">=", "2026-12-01"],
                ["date", "<", "2027-01-01"],
                ["date", "<=", "2026-11-19"]
            ])
        );
        let before = ctx.previous("q").unwrap();
        assert_eq!(before.render_text("{{param:q}}"), "2026-10-31..2026-11-09");
        // Unpicked and without a default: the filter is off.
        let none = ParamContext::new(&defs[1..], &BTreeMap::new(), today);
        assert_eq!(
            none.bind_domain(&json!([["d", "<=", "{{param:q.to}}"]])),
            json!([])
        );
    }

    #[test]
    fn widgets_report_the_parameters_they_use() {
        let defs: Vec<DashboardParam> = serde_json::from_value(json!([
            {"id": "mes", "label": "Mes", "kind": "month"},
            {"id": "q", "label": "Q", "kind": "text"},
            {"id": "user", "label": "U", "kind": "text"}
        ]))
        .unwrap();
        let spec: super::super::WidgetSpec = serde_json::from_value(json!({
            "kind": "kpi", "model": "sale.order", "compare_param": "mes",
            "target": "concat('{{param:user}}')",
            "domain": [["name", "ilike", "{{param: q}}"], ["x", "=", "{{param:mesa}}"]]
        }))
        .unwrap();
        assert_eq!(used_params(&spec, &defs), ["mes", "q"]);

        // Nor do a target or computed columns: parameters are never bound there.
        let table: super::super::WidgetSpec = serde_json::from_value(json!({
            "kind": "table", "model": "sale.order", "fields": ["name"],
            "domain": [["name", "ilike", "{{param:q}}"]],
            "columns": [{"name": "c", "expr": "concat('{{param:user}}')", "tone": "'{{param:mes}}'"}]
        }))
        .unwrap();
        assert_eq!(used_params(&table, &defs), ["q"]);

        // Markdown prose and artifact HTML mentioning param:id must not produce false positives.
        let md: super::super::WidgetSpec = serde_json::from_value(json!({
            "kind": "markdown",
            "content": "Use param:q or {{param:user}} in domains"
        }))
        .unwrap();
        assert!(used_params(&md, &defs).is_empty());

        let art: super::super::WidgetSpec = serde_json::from_value(json!({
            "kind": "artifact",
            "html": "<div>param:q {{param:user}}</div>",
            "datasets": [{"name": "d", "kind": "search_count", "model": "sale.order",
                          "domain": [["state", "=", "{{param:mes}}"]]}]
        }))
        .unwrap();
        assert_eq!(used_params(&art, &defs), ["mes"]);

        let text: super::super::WidgetSpec = serde_json::from_value(json!({
            "kind": "text",
            "template": "Mention param:user outside tags\n{{#if param:q}}{{= mes.year}}{{/if}}",
            "datasets": []
        }))
        .unwrap();
        assert_eq!(used_params(&text, &defs), ["mes", "q"]);
    }

    #[test]
    fn expands_date_and_time_placeholders_in_domains() {
        use chrono::TimeZone;
        let now = Utc.with_ymd_and_hms(2026, 11, 26, 14, 30, 0).unwrap();
        let domain = json!([
            ["create_date", ">=", "{{days_ago:7}}"],
            ["write_date", "<=", "{{hours_ago:2}}"],
            ["date", "=", "{{today}}"],
            ["state", "=", "draft"]
        ]);
        let expanded = expand_domain_placeholders(&domain, now.date_naive(), now);
        assert_eq!(
            expanded,
            json!([
                ["create_date", ">=", "2026-11-19"],
                ["write_date", "<=", "2026-11-26 12:30:00"],
                ["date", "=", "2026-11-26"],
                ["state", "=", "draft"]
            ])
        );
    }
}
