//! The small expression language of computed table columns: arithmetic, comparisons and a few
//! functions over a row's fields. It reads values only; there is nothing to call outside it.
use chrono::NaiveDate;
use serde_json::{Map, Value, json};

const MAX_LEN: usize = 300;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone)]
enum Node {
    Lit(Value),
    Field(String),
    Unary(char, Box<Node>),
    Binary(&'static str, Box<Node>, Box<Node>),
    Call(String, Vec<Node>),
}

#[derive(Debug, Clone)]
pub(crate) struct Expr(Node);

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
}

const OPS: &[&str] = &[
    "&&", "||", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "%", "!", "(", ")", ",",
];
const FUNCTIONS: &[&str] = &[
    "if",
    "round",
    "pct",
    "min",
    "max",
    "abs",
    "coalesce",
    "concat",
    "days_since",
    "days_until",
    "today",
    "len",
];

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit()
            || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit))
        {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            out.push(Tok::Num(
                text.parse().map_err(|_| format!("bad number {text}"))?,
            ));
        } else if c == '\'' || c == '"' {
            let mut s = String::new();
            i += 1;
            while i < chars.len() && chars[i] != c {
                s.push(chars[i]);
                i += 1;
            }
            if i >= chars.len() {
                return Err("unterminated string".into());
            }
            i += 1;
            out.push(Tok::Str(s));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
        } else {
            let rest: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = OPS
                .iter()
                .find(|op| rest.starts_with(**op))
                .ok_or_else(|| format!("unexpected {c}"))?;
            i += op.chars().count();
            out.push(Tok::Op(op));
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek_op(&self, op: &str) -> bool {
        matches!(self.toks.get(self.pos), Some(Tok::Op(o)) if *o == op)
    }
    fn eat_op(&mut self, op: &str) -> bool {
        let found = self.peek_op(op);
        if found {
            self.pos += 1;
        }
        found
    }
    fn binary(
        &mut self,
        ops: &[&'static str],
        next: fn(&mut Self) -> Result<Node, String>,
    ) -> Result<Node, String> {
        let mut left = next(self)?;
        'outer: loop {
            for op in ops {
                if self.eat_op(op) {
                    let right = next(self)?;
                    left = Node::Binary(op, Box::new(left), Box::new(right));
                    continue 'outer;
                }
            }
            return Ok(left);
        }
    }
    fn expr(&mut self) -> Result<Node, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("expression nests too deep".into());
        }
        let node = self.binary(&["||"], |p| {
            p.binary(&["&&"], |p| {
                p.binary(&["==", "!=", "<=", ">=", "<", ">"], |p| {
                    p.binary(&["+", "-"], |p| p.binary(&["*", "/", "%"], Self::unary))
                })
            })
        });
        self.depth -= 1;
        node
    }
    fn unary(&mut self) -> Result<Node, String> {
        for op in ['!', '-'] {
            if self.eat_op(if op == '!' { "!" } else { "-" }) {
                return Ok(Node::Unary(op, Box::new(self.unary()?)));
            }
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<Node, String> {
        let tok = self
            .toks
            .get(self.pos)
            .cloned()
            .ok_or("expression ends early")?;
        self.pos += 1;
        match tok {
            Tok::Num(n) => Ok(Node::Lit(json!(n))),
            Tok::Str(s) => Ok(Node::Lit(Value::String(s))),
            Tok::Op("(") => {
                let inner = self.expr()?;
                if !self.eat_op(")") {
                    return Err("missing )".into());
                }
                Ok(inner)
            }
            Tok::Ident(name) => match name.as_str() {
                "true" => Ok(Node::Lit(json!(true))),
                "false" => Ok(Node::Lit(json!(false))),
                "null" => Ok(Node::Lit(Value::Null)),
                _ if self.eat_op("(") => {
                    if !FUNCTIONS.contains(&name.as_str()) {
                        return Err(format!("unknown function {name}"));
                    }
                    let mut args = Vec::new();
                    if !self.eat_op(")") {
                        loop {
                            args.push(self.expr()?);
                            if self.eat_op(")") {
                                break;
                            }
                            if !self.eat_op(",") {
                                return Err("expected , or )".into());
                            }
                        }
                    }
                    Ok(Node::Call(name, args))
                }
                _ => Ok(Node::Field(name)),
            },
            Tok::Op(op) => Err(format!("unexpected {op}")),
        }
    }
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Whether a value counts as true; a dataset (an object with `total_count`) by its count.
pub(super) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => o.get("total_count").map_or(!o.is_empty(), truthy),
    }
}

/// A number as text: whole numbers without decimals, others to at most `decimals` places.
pub(super) fn format_number(f: f64, decimals: Option<usize>) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        return format!("{}", f as i64);
    }
    let Some(d) = decimals else {
        return f.to_string();
    };
    let s = format!("{f:.d$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

/// A value as text; a list joins its items.
pub(super) fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n
            .as_f64()
            .map_or_else(|| n.to_string(), |f| format_number(f, None)),
        Value::Array(items) => items.iter().map(text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// A value as a number for `==`: strings only when they read as one; null and others never.
fn strict_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn number(f: f64) -> Value {
    if f.is_finite() { json!(f) } else { Value::Null }
}

fn date_of(v: &Value) -> Option<NaiveDate> {
    let s = v.as_str()?;
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// A field of the row; a many2one reads as its name, `field.id` as its id.
fn field(row: &Map<String, Value>, name: &str) -> Value {
    if let Some(v) = row.get(name) {
        return match v {
            Value::Array(pair) if pair.len() == 2 && pair[0].is_number() => pair[1].clone(),
            Value::Bool(false) => Value::Null,
            other => other.clone(),
        };
    }
    if let Some(base) = name.strip_suffix(".id")
        && let Some(Value::Array(pair)) = row.get(base)
    {
        return pair.first().cloned().unwrap_or(Value::Null);
    }
    Value::Null
}

impl Expr {
    pub(crate) fn parse(src: &str) -> Result<Self, String> {
        if src.trim().is_empty() || src.len() > MAX_LEN {
            return Err("an expression takes 1 to 300 characters".into());
        }
        let mut p = Parser {
            toks: lex(src)?,
            pos: 0,
            depth: 0,
        };
        let node = p.expr()?;
        if p.pos != p.toks.len() {
            return Err("unexpected text after the expression".into());
        }
        Ok(Self(node))
    }

    pub(crate) fn eval(&self, row: &Map<String, Value>, today: NaiveDate) -> Value {
        eval(&self.0, row, today)
    }
}

fn eval(node: &Node, row: &Map<String, Value>, today: NaiveDate) -> Value {
    let ev = |n: &Node| eval(n, row, today);
    match node {
        Node::Lit(v) => v.clone(),
        Node::Field(name) => field(row, name),
        Node::Unary('!', x) => json!(!truthy(&ev(x))),
        Node::Unary(_, x) => number(-num(&ev(x))),
        Node::Binary(op, a, b) => {
            let (a, b) = (ev(a), ev(b));
            match *op {
                "&&" => json!(truthy(&a) && truthy(&b)),
                "||" => json!(truthy(&a) || truthy(&b)),
                "==" | "!=" => {
                    let same = if a.is_number() || b.is_number() {
                        strict_num(&a)
                            .zip(strict_num(&b))
                            .is_some_and(|(x, y)| x == y)
                    } else {
                        text(&a) == text(&b)
                    };
                    json!(same == (*op == "=="))
                }
                "<" | "<=" | ">" | ">=" => {
                    let ord = if a.is_string() && b.is_string() {
                        text(&a).cmp(&text(&b))
                    } else {
                        num(&a)
                            .partial_cmp(&num(&b))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    };
                    json!(match *op {
                        "<" => ord.is_lt(),
                        "<=" => ord.is_le(),
                        ">" => ord.is_gt(),
                        _ => ord.is_ge(),
                    })
                }
                "+" if a.is_string() || b.is_string() => Value::String(text(&a) + &text(&b)),
                "+" => number(num(&a) + num(&b)),
                "-" => number(num(&a) - num(&b)),
                "*" => number(num(&a) * num(&b)),
                "/" => number(num(&a) / num(&b)),
                _ => number(num(&a) % num(&b)),
            }
        }
        Node::Call(name, args) => {
            let arg = |i: usize| args.get(i).map(ev).unwrap_or(Value::Null);
            match name.as_str() {
                "if" => {
                    if truthy(&arg(0)) {
                        arg(1)
                    } else {
                        arg(2)
                    }
                }
                "round" => {
                    let p = 10f64.powi(num(&arg(1)).clamp(0.0, 6.0) as i32);
                    number((num(&arg(0)) * p).round() / p)
                }
                "pct" => {
                    let d = num(&arg(1));
                    if d == 0.0 {
                        json!(0.0)
                    } else {
                        number(num(&arg(0)) / d * 100.0)
                    }
                }
                "min" => number(num(&arg(0)).min(num(&arg(1)))),
                "max" => number(num(&arg(0)).max(num(&arg(1)))),
                "abs" => number(num(&arg(0)).abs()),
                "coalesce" => args.iter().map(ev).find(truthy).unwrap_or(Value::Null),
                "concat" => Value::String(args.iter().map(|a| text(&ev(a))).collect()),
                "days_since" => {
                    date_of(&arg(0)).map_or(Value::Null, |d| json!((today - d).num_days()))
                }
                "days_until" => {
                    date_of(&arg(0)).map_or(Value::Null, |d| json!((d - today).num_days()))
                }
                "today" => json!(today.format("%Y-%m-%d").to_string()),
                "len" => match arg(0) {
                    Value::Array(a) => json!(a.len()),
                    Value::String(s) => json!(s.chars().count()),
                    _ => json!(0),
                },
                _ => Value::Null,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_over_row_fields() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let row = json!({"planned": 40.0, "spent": 50.0, "user_id": [7, "User A"], "date": "2026-11-30", "done": false});
        let row = row.as_object().unwrap();
        let eval = |s: &str| Expr::parse(s).unwrap().eval(row, today);
        assert_eq!(eval("planned - spent"), json!(-10.0));
        assert_eq!(eval("round(pct(spent, planned), 1)"), json!(125.0));
        assert_eq!(eval("if(spent > planned, 'danger', 'ok')"), json!("danger"));
        assert_eq!(
            eval("concat(user_id, ' #', user_id.id)"),
            json!("User A #7")
        );
        assert_eq!(eval("days_since(date)"), json!(2));
        assert_eq!(eval("!done && pct(0, 0) == 0"), json!(true));
        assert_eq!(eval("missing + 1"), json!(1.0));
        assert_eq!(eval("'abc' == 0"), json!(false));
        assert_eq!(eval("missing == 0"), json!(false));
        assert_eq!(eval("missing != 0"), json!(true));
        assert_eq!(eval("'2' == 2"), json!(true));
        assert_eq!(
            eval("done == 0"),
            json!(false),
            "an unset value is not zero"
        );
        assert_eq!(eval("planned == 40"), json!(true));
        assert!(Expr::parse("system('x')").is_err());
        assert!(Expr::parse("1 +").is_err());
        assert!(Expr::parse(&"(".repeat(40)).is_err());
    }
}
