//! Text widget templates: Markdown with `{{dataset}}`, `{{dataset.field}}`, `{{param:id}}`,
//! `{{= expression}}`, `{{#each dataset}}…{{/each}}` and `{{#if x}}…{{else}}…{{/if}}`.
use super::{
    expr::{Expr, field_opt, format_number, truthy},
    params::ParamContext,
};
use chrono::NaiveDate;
use serde_json::Value;

const MAX_OUTPUT: usize = 100_000;
const MAX_NESTING: usize = 8;
const MAX_STEPS: usize = 200_000;

#[derive(Debug)]
enum Node {
    Text(String),
    Var(String),
    Expr(Expr),
    Each(String, Vec<Node>),
    If(String, Vec<Node>, Vec<Node>),
}

#[derive(Debug)]
pub(crate) struct Template(Vec<Node>);

enum Tag {
    Text(String),
    Var(String),
    Expr(Expr),
    Open(&'static str, String),
    Else,
    Close(&'static str),
}

fn tags(src: &str) -> Result<Vec<Tag>, String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(start) = rest.find("{{") {
        if start > 0 {
            out.push(Tag::Text(rest[..start].to_owned()));
        }
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or("a {{ is not closed")?;
        let inner = after[..end].trim();
        out.push(if let Some(e) = inner.strip_prefix('=') {
            Tag::Expr(Expr::parse(e.trim())?)
        } else if let Some(arg) = inner.strip_prefix("#each ") {
            Tag::Open("each", arg.trim().to_owned())
        } else if let Some(arg) = inner.strip_prefix("#if ") {
            Tag::Open("if", arg.trim().to_owned())
        } else if inner == "else" {
            Tag::Else
        } else if inner == "/each" {
            Tag::Close("each")
        } else if inner == "/if" {
            Tag::Close("if")
        } else if inner.is_empty() || inner.starts_with('#') || inner.starts_with('/') {
            return Err(format!("unknown tag {{{{{inner}}}}}"));
        } else {
            Tag::Var(inner.to_owned())
        });
        rest = &after[end + 2..];
    }
    if !rest.is_empty() {
        out.push(Tag::Text(rest.to_owned()));
    }
    Ok(out)
}

/// Builds nodes until the block `closing` ends (or the input, at the top level).
fn build(
    tags: &mut std::iter::Peekable<std::vec::IntoIter<Tag>>,
    closing: Option<&'static str>,
    depth: usize,
) -> Result<(Vec<Node>, bool), String> {
    if depth > MAX_NESTING {
        return Err("blocks nest too deep".into());
    }
    let mut nodes = Vec::new();
    while let Some(tag) = tags.next() {
        match tag {
            Tag::Text(t) => nodes.push(Node::Text(t)),
            Tag::Var(v) => nodes.push(Node::Var(v)),
            Tag::Expr(e) => nodes.push(Node::Expr(e)),
            Tag::Open(kind, arg) => {
                let (body, saw_else) = build(tags, Some(kind), depth + 1)?;
                if kind == "each" {
                    if saw_else {
                        return Err("{{else}} belongs in {{#if}}".into());
                    }
                    nodes.push(Node::Each(arg, body));
                } else {
                    let otherwise = if saw_else {
                        build(tags, Some("if"), depth + 1)?.0
                    } else {
                        Vec::new()
                    };
                    nodes.push(Node::If(arg, body, otherwise));
                }
            }
            Tag::Else if closing == Some("if") => return Ok((nodes, true)),
            Tag::Close(kind) if closing == Some(kind) => return Ok((nodes, false)),
            Tag::Else | Tag::Close(_) => {
                return Err("a block tag does not match its opening".into());
            }
        }
    }
    match closing {
        None => Ok((nodes, false)),
        Some(kind) => Err(format!("{{{{#{kind}}}}} is not closed")),
    }
}

static NULL: Value = Value::Null;

/// The value a step reaches; a many2one pair reads as its name, `.id` as its id.
fn step<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Object(map) => map.get(key).unwrap_or(&NULL),
        Value::Array(pair) if key == "id" && pair.len() == 2 && pair[0].is_number() => &pair[0],
        Value::Array(items) => key
            .parse::<usize>()
            .ok()
            .and_then(|i| items.get(i))
            .unwrap_or(&NULL),
        _ => &NULL,
    }
}

fn resolve<'a>(scopes: &[&'a Value], path: &str) -> &'a Value {
    for &scope in scopes.iter().rev() {
        let mut parts = path.split('.');
        let first = parts.next().unwrap_or_default();
        let mut value = step(scope, first);
        if value.is_null() {
            continue;
        }
        for part in parts {
            value = step(value, part);
        }
        return value;
    }
    &NULL
}

/// What `{{x}}` prints: a dataset prints its count.
fn display(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(false) => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(pair) if pair.len() == 2 && pair[0].is_number() => display(&pair[1]),
        Value::Array(items) => items.len().to_string(),
        Value::Object(map) => map.get("total_count").map_or_else(String::new, display),
        Value::Number(n) => n
            .as_f64()
            .map_or_else(|| n.to_string(), |f| format_number(f, Some(2))),
        other => other.to_string(),
    }
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        Value::Object(map) => map
            .get("rows")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice),
        _ => &[],
    }
}

struct Ctx<'a> {
    params: &'a ParamContext,
    today: NaiveDate,
    out: String,
    /// Nodes and loop turns left before the render stops: nested loops multiply.
    steps: usize,
    done: bool,
}

impl Template {
    pub(crate) fn parse(src: &str) -> Result<Self, String> {
        let mut iter = tags(src)?.into_iter().peekable();
        Ok(Self(build(&mut iter, None, 0)?.0))
    }

    /// Renders over the datasets (by name) and the dashboard's parameters.
    pub(crate) fn render(&self, data: &Value, params: &ParamContext, today: NaiveDate) -> String {
        let mut ctx = Ctx {
            params,
            today,
            out: String::new(),
            steps: MAX_STEPS,
            done: false,
        };
        render(&self.0, &mut vec![data], &mut ctx);
        ctx.out
    }
}

fn render(nodes: &[Node], scopes: &mut Vec<&Value>, ctx: &mut Ctx<'_>) {
    for node in nodes {
        if ctx.done {
            return;
        }
        if ctx.out.len() > MAX_OUTPUT || ctx.steps == 0 {
            ctx.out.push('…');
            ctx.done = true;
            return;
        }
        ctx.steps -= 1;
        match node {
            Node::Text(t) => ctx.out.push_str(t),
            Node::Var(path) => {
                let text = match path.strip_prefix("param:") {
                    Some(reference) => ctx
                        .params
                        .render_text(&format!("{{{{param:{reference}}}}}")),
                    None => display(resolve(scopes, path)),
                };
                ctx.out.push_str(&text);
            }
            Node::Expr(e) => {
                let value = e.eval_with(
                    &|name| {
                        for &scope in scopes.iter().rev() {
                            if let Some(map) = scope.as_object()
                                && let Some(v) = field_opt(map, name)
                            {
                                return v;
                            }
                        }
                        ctx.params.value(name).unwrap_or(Value::Null)
                    },
                    ctx.today,
                );
                ctx.out.push_str(&display(&value));
            }
            Node::Each(path, body) => {
                for item in items(resolve(scopes, path)) {
                    if ctx.done || ctx.steps == 0 {
                        break;
                    }
                    ctx.steps -= 1;
                    scopes.push(item);
                    render(body, scopes, ctx);
                    scopes.pop();
                }
            }
            Node::If(path, then, otherwise) => {
                let cond = if let Some(reference) = path.strip_prefix("param:") {
                    ctx.params
                        .value(reference.trim())
                        .is_some_and(|v| truthy(&v))
                } else {
                    truthy(resolve(scopes, path))
                };
                let branch = if cond { then } else { otherwise };
                render(branch, scopes, ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn renders_counts_loops_and_branches() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let defs = serde_json::from_value::<Vec<super::super::params::DashboardParam>>(
            json!([{"id": "month", "label": "Month", "kind": "month"}]),
        )
        .unwrap();
        let params = ParamContext::new(&defs, &BTreeMap::new(), today);
        let data = json!({
            "late": {"rows": [{"name": "T1", "user_id": [7, "User A"], "h": 3.0}, {"name": "T2", "user_id": false, "h": 1.5}], "total_count": 2},
            "open": 0
        });
        let tpl = Template::parse(
            "*{{param:month}}*: {{late}} items\n{{#each late}}- {{name}} ({{user_id}}{{#if user_id}} #{{user_id.id}}{{else}}unassigned{{/if}}) {{= h * 2}}h\n{{/each}}{{#if open}}some{{else}}none open{{/if}}",
        )
        .unwrap();
        assert_eq!(
            tpl.render(&data, &params, today),
            "*2026-12*: 2 items\n- T1 (User A #7) 6h\n- T2 (unassigned) 3h\nnone open"
        );
        assert!(Template::parse("{{#each x}}open").is_err());
        assert!(Template::parse("{{#each x}}{{else}}{{/each}}").is_err());
        assert!(Template::parse("{{= rm(1)}}").is_err());
        assert_eq!(
            Template::parse("{{= 0 - 0.001}}|{{= 0.5 - 0.5}}")
                .unwrap()
                .render(&data, &params, today),
            "0|0",
            "no negative zero"
        );
    }

    #[test]
    fn nested_loops_stop_at_the_work_budget() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let rows: Vec<Value> = (0..500).map(|i| json!({"n": i})).collect();
        let data = json!({"a": {"rows": rows}});
        let tpl = Template::parse(
            "{{#each a}}{{#each a}}{{#each a}}{{#each a}}x{{/each}}{{/each}}{{/each}}{{/each}}",
        )
        .unwrap();
        let started = std::time::Instant::now();
        let out = tpl.render(&data, &ParamContext::default(), today);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(out.ends_with('…') && out.len() < MAX_STEPS, "{}", out.len());
    }

    #[test]
    fn if_resolves_params_and_expr_resolves_outer_scopes_and_params() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let defs = serde_json::from_value::<Vec<super::super::params::DashboardParam>>(json!([
            {"id": "month", "label": "Month", "kind": "month"},
            {"id": "q", "label": "Query", "kind": "text"},
            {"id": "mult", "label": "Multiplier", "kind": "text"}
        ]))
        .unwrap();
        let given = BTreeMap::from([("mult".into(), json!(10))]);
        let params = ParamContext::new(&defs, &given, today);
        let data = json!({
            "base": 5,
            "items": {
                "rows": [
                    {"name": "A", "v": 2},
                    {"name": "B", "v": 3, "base": 100}
                ],
                "total_count": 2
            }
        });
        let tpl = Template::parse(
            "{{#if param:month}}Y{{else}}N{{/if}}|{{#if param:q}}Q{{else}}noq{{/if}}|{{#each items}}{{name}}:{{= v * mult + base}},{{/each}}|{{= items.total_count}}",
        )
        .unwrap();
        assert_eq!(tpl.render(&data, &params, today), "Y|noq|A:25,B:130,|2");
    }
}
