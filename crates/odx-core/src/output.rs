//! Shared result envelope, compact formatting and final size limits.
use crate::error::OdxError;
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Final response size limit; MCP JSON counts both representations.
pub const MAX_OUTPUT: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Validation or denial before sending to Odoo.
    NotSent,
    /// Known Odoo or network failure.
    Failed,
    /// The write may have applied; never retry automatically.
    Uncertain,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotSent => "not_sent",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
        }
    }
}

/// Error codes whose message is Odoo or network detail the desktop may show.
pub fn shows_upstream_detail(code: &str) -> bool {
    matches!(
        code,
        "upstream_error" | "upstream_network" | "upstream_timeout"
    )
}

/// Error codes published in the API/MCP envelope. Each maps explicitly to its HTTP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidArguments,
    Unauthenticated,
    NotFound,
    Forbidden,
    EnvironmentUnavailable,
    ApprovalRejected,
    ApprovalRevoked,
    ApprovalExpired,
    Cancelled,
    RequestTooLarge,
    OutputTooLarge,
    CapacityExceeded,
    IncompatibleProtocol,
    IncompatibleMethod,
    ApprovalConflict,
    Ambiguous,
    UpstreamAuth,
    UpstreamError,
    UpstreamNetwork,
    UncertainResult,
    UpstreamTimeout,
    OutputStorageError,
    AuditUnavailable,
    ConfirmationRequired,
    Desktop,
    Export,
    Locked,
    ServiceUnavailable,
    Terminal,
    Timeout,
    Unavailable,
}
impl ErrorCode {
    pub const ALL: &[ErrorCode] = &[
        Self::InvalidArguments,
        Self::Unauthenticated,
        Self::NotFound,
        Self::Forbidden,
        Self::EnvironmentUnavailable,
        Self::ApprovalRejected,
        Self::ApprovalRevoked,
        Self::ApprovalExpired,
        Self::Cancelled,
        Self::RequestTooLarge,
        Self::OutputTooLarge,
        Self::CapacityExceeded,
        Self::IncompatibleProtocol,
        Self::IncompatibleMethod,
        Self::ApprovalConflict,
        Self::Ambiguous,
        Self::UpstreamAuth,
        Self::UpstreamError,
        Self::UpstreamNetwork,
        Self::UncertainResult,
        Self::UpstreamTimeout,
        Self::OutputStorageError,
        Self::AuditUnavailable,
        Self::ConfirmationRequired,
        Self::Desktop,
        Self::Export,
        Self::Locked,
        Self::ServiceUnavailable,
        Self::Terminal,
        Self::Timeout,
        Self::Unavailable,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidArguments => "invalid_arguments",
            Self::Unauthenticated => "unauthenticated",
            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::EnvironmentUnavailable => "environment_unavailable",
            Self::ApprovalRejected => "approval_rejected",
            Self::ApprovalRevoked => "approval_revoked",
            Self::ApprovalExpired => "approval_expired",
            Self::Cancelled => "cancelled",
            Self::RequestTooLarge => "request_too_large",
            Self::OutputTooLarge => "output_too_large",
            Self::CapacityExceeded => "capacity_exceeded",
            Self::IncompatibleProtocol => "incompatible_protocol",
            Self::IncompatibleMethod => "incompatible_method",
            Self::ApprovalConflict => "approval_conflict",
            Self::Ambiguous => "ambiguous",
            Self::UpstreamAuth => "upstream_auth",
            Self::UpstreamError => "upstream_error",
            Self::UpstreamNetwork => "upstream_network",
            Self::UncertainResult => "uncertain_result",
            Self::UpstreamTimeout => "upstream_timeout",
            Self::OutputStorageError => "output_storage_error",
            Self::AuditUnavailable => "audit_unavailable",
            Self::ConfirmationRequired => "confirmation_required",
            Self::Desktop => "desktop",
            Self::Export => "export",
            Self::Locked => "locked",
            Self::ServiceUnavailable => "service_unavailable",
            Self::Terminal => "terminal",
            Self::Timeout => "timeout",
            Self::Unavailable => "unavailable",
        }
    }
    pub fn http_status(self) -> u16 {
        match self {
            Self::InvalidArguments => 400,
            Self::Unauthenticated => 401,
            Self::NotFound => 404,
            Self::Forbidden
            | Self::EnvironmentUnavailable
            | Self::ApprovalRejected
            | Self::ApprovalRevoked => 403,
            Self::ApprovalExpired | Self::Cancelled => 408,
            Self::RequestTooLarge | Self::OutputTooLarge => 413,
            Self::CapacityExceeded => 429,
            Self::IncompatibleProtocol
            | Self::IncompatibleMethod
            | Self::ApprovalConflict
            | Self::Ambiguous => 409,
            Self::UpstreamAuth
            | Self::UpstreamError
            | Self::UpstreamNetwork
            | Self::UncertainResult => 502,
            Self::UpstreamTimeout => 504,
            Self::OutputStorageError => 507,
            Self::AuditUnavailable
            | Self::ConfirmationRequired
            | Self::Desktop
            | Self::Export
            | Self::Locked
            | Self::ServiceUnavailable
            | Self::Terminal
            | Self::Timeout
            | Self::Unavailable => 503,
        }
    }
}
impl PartialEq<&str> for ErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}
impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl serde::Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct ToolError {
    pub code: ErrorCode,
    pub message: String,
    pub outcome: Outcome,
    /// Desktop-only localization metadata; deliberately omitted from API/MCP envelopes.
    pub ui_code: Option<&'static str>,
    pub ui_params: Value,
}
impl ToolError {
    pub fn new(code: ErrorCode, message: impl Into<String>, outcome: Outcome) -> Self {
        Self {
            code,
            message: message.into(),
            outcome,
            ui_code: None,
            ui_params: Value::Object(Map::new()),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArguments, message, Outcome::NotSent)
    }
    pub fn with_ui_error(mut self, code: &'static str, params: Value) -> Self {
        self.ui_code = Some(code);
        self.ui_params = params;
        self
    }
    /// A refusal that names the rules behind it, to agents in `message` and localized to the user.
    pub(crate) fn blocked(why: &str, rules: Vec<crate::policy::RuleTrace>) -> Self {
        let names: Vec<String> = rules.iter().map(|rule| rule.describe()).collect();
        let error = OdxError::RuleDenied(rules);
        Self::new(
            ErrorCode::Forbidden,
            format!("{why}: {}", names.join(", ")),
            Outcome::NotSent,
        )
        .with_ui_error(error.code(), error.ui_params())
    }
    pub fn http_status(&self) -> u16 {
        self.code.http_status()
    }
    /// API error envelope. Odoo errors add details.exception/kind/message; retryable tells a script whether the
    /// same call may simply be repeated later.
    pub fn envelope(&self, request_id: &str) -> Value {
        let details = (self.code == ErrorCode::UpstreamError)
            .then(|| exception_details(&self.message))
            .flatten();
        let retryable = self.outcome != Outcome::Uncertain
            && (matches!(
                self.code,
                ErrorCode::CapacityExceeded
                    | ErrorCode::UpstreamNetwork
                    | ErrorCode::UpstreamTimeout
            ) || details.as_ref().is_some_and(|d| d["kind"] == "concurrency"));
        let mut error = json!({
            "code": self.code.as_str(),
            "message": self.message,
            "request_id": request_id,
            "outcome": self.outcome,
            "retryable": retryable,
        });
        if let Some(details) = details {
            error["details"] = details;
        }
        json!({ "error": error })
    }
    /// Compact MCP error text with isError.
    pub fn compact(&self) -> String {
        format!(
            "error {} ({}): {}",
            self.code,
            self.outcome.as_str(),
            self.message
        )
    }
}

/// A Python exception class as Odoo reports it: `odoo.exceptions.ValidationError`, `KeyError`.
pub(crate) fn is_exception_name(name: &str) -> bool {
    name.len() <= 128
        && name.rsplit('.').next().is_some_and(|last| {
            last.starts_with(|c: char| c.is_ascii_uppercase())
                && last.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        && name.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// Split `exception: message` from an Odoo error into exception, a stable kind and the message.
fn exception_details(message: &str) -> Option<Value> {
    let (name, text) = message.split_once(": ")?;
    if !is_exception_name(name) {
        return None;
    }
    let class = name.rsplit('.').next().unwrap_or(name);
    let kind = match class {
        "ValidationError" => "validation",
        "UserError" | "Warning" | "RedirectWarning" | "except_orm" => "user_error",
        "AccessError" | "AccessDenied" => "access",
        "MissingError" => "missing",
        "KeyError" | "ValueError" | "TypeError" | "AttributeError" | "IndexError" => {
            "invalid_request"
        }
        "SerializationFailure"
        | "TransactionRollbackError"
        | "LockNotAvailable"
        | "DeadlockDetected"
        | "ConcurrentUpdate" => "concurrency",
        "IntegrityError"
        | "UniqueViolation"
        | "NotNullViolation"
        | "ForeignKeyViolation"
        | "CheckViolation" => "integrity",
        _ => "server",
    };
    Some(json!({"exception": name, "kind": kind, "message": text}))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Compact,
    Json,
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub data: Value,
    pub meta: Map<String, Value>,
    pub format: Format,
    pub trunc: usize,
}
impl ToolOutput {
    pub(crate) fn compact(data: Value) -> Self {
        Self {
            data,
            meta: Map::new(),
            format: Format::Compact,
            trunc: 200,
        }
    }
    pub fn envelope(&self) -> Value {
        if self.meta.is_empty() {
            json!({"data": self.data})
        } else {
            json!({"data": self.data, "meta": self.meta})
        }
    }
    pub fn warn(&mut self, code: &str, message: impl Into<String>) {
        let warnings = self
            .meta
            .entry("warnings")
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(list) = warnings {
            list.push(json!({"code": code, "message": message.into()}));
        }
    }
    /// Record page; fetched may include one continuation row.
    pub fn page(&mut self, limit: usize, offset: usize) {
        if let Value::Array(rows) = &mut self.data {
            let page = page_of(rows, limit, offset);
            self.meta.insert("page".into(), page);
        }
    }
}

/// Page metadata for rows already starting at `offset`; drop the extra continuation row.
pub(crate) fn page_of(rows: &mut Vec<Value>, limit: usize, offset: usize) -> Value {
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let mut page =
        json!({"limit": limit, "offset": offset, "returned": rows.len(), "has_more": has_more});
    if has_more {
        page["next_offset"] = json!(offset + rows.len());
    }
    page
}

/// Transport-ready representation.
#[derive(Debug)]
pub struct Rendered {
    pub text: String,
    pub structured: Option<Value>,
}
impl Rendered {
    /// Bytes as sent inside JSON-RPC: the text is escaped there, and control characters grow to six bytes.
    fn size(&self) -> usize {
        serde_json::to_string(&self.text).map_or(usize::MAX, |t| t.len())
            + self.structured.as_ref().map_or(0, |v| v.to_string().len())
    }
}

pub fn render(output: &ToolOutput) -> Rendered {
    match output.format {
        Format::Json => {
            let envelope = output.envelope();
            Rendered {
                text: envelope.to_string(),
                structured: Some(envelope),
            }
        }
        Format::Compact => Rendered {
            text: compact(output),
            structured: None,
        },
    }
}

/// Fit the final limit by dropping whole rows and marking truncation. Return output_too_large if no rows can be dropped.
pub fn fit(output: ToolOutput) -> Result<(ToolOutput, Rendered), ToolError> {
    fit_with(output, Rendered::size)
}
/// `fit` with the transport's own measure of what it sends.
pub fn fit_with(
    mut output: ToolOutput,
    size: impl Fn(&Rendered) -> usize,
) -> Result<(ToolOutput, Rendered), ToolError> {
    loop {
        let rendered = render(&output);
        if size(&rendered) <= MAX_OUTPUT {
            return Ok((output, rendered));
        }
        let Value::Array(rows) = &mut output.data else {
            return Err(ToolError::new(
                ErrorCode::OutputTooLarge,
                format!(
                    "result uses {} bytes, exceeding the {MAX_OUTPUT} limit",
                    size(&rendered)
                ),
                Outcome::Failed,
            ));
        };
        if rows.len() <= 1 {
            return Err(ToolError::new(
                ErrorCode::OutputTooLarge,
                "a single row exceeds the output limit; request fewer fields",
                Outcome::Failed,
            ));
        }
        // Drop rows proportionally to overflow, with a minimum of one.
        let keep = (rows.len() * MAX_OUTPUT / size(&rendered)).clamp(1, rows.len() - 1);
        rows.truncate(keep);
        let returned = rows.len();
        output.meta.insert("truncated".into(), json!(true));
        if let Some(Value::Object(page)) = output.meta.get_mut("page") {
            let offset = page.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            page.insert("returned".into(), json!(returned));
            page.insert("has_more".into(), json!(true));
            page.insert("next_offset".into(), json!(offset + returned));
        }
    }
}

fn cell(value: &Value, trunc: usize) -> String {
    let mut raw = match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    // Truncate before escaping to preserve TSV escape sequences.
    let textual = matches!(value, Value::String(_) | Value::Array(_) | Value::Object(_));
    let cut = textual && trunc > 0 && raw.chars().count() > trunc;
    if cut {
        raw = raw.chars().take(trunc).collect();
    }
    let mut escaped = raw
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    if cut {
        escaped.push('…');
    }
    escaped
}

/// TSV with headers in encounter order; trunc=0 preserves full cells.
fn table(rows: &[Value], trunc: usize) -> String {
    let mut columns: Vec<String> = Vec::new();
    for row in rows {
        for key in row.as_object().into_iter().flat_map(|o| o.keys()) {
            if !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    let mut lines = vec![columns.join("\t")];
    for row in rows {
        lines.push(
            columns
                .iter()
                .map(|c| row.get(c).map_or(String::new(), |v| cell(v, trunc)))
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    lines.join("\n")
}

/// File TSV without cell truncation or pagination footer.
pub(crate) fn tsv(rows: &[Value]) -> String {
    let mut text = table(rows, 0);
    text.push('\n');
    text
}

fn compact(output: &ToolOutput) -> String {
    let mut text = match &output.data {
        Value::Array(rows) if !rows.is_empty() && rows.iter().all(Value::is_object) => {
            table(rows, output.trunc)
        }
        Value::Array(rows) if rows.is_empty() => "(no results)".into(),
        other => other.to_string(),
    };
    if let Some(Value::Object(page)) = output.meta.get("page") {
        let get = |k: &str| page.get(k).cloned().unwrap_or(Value::Null);
        text.push_str(&format!(
            "\n# page offset={} returned={} more={}",
            get("offset"),
            get("returned"),
            if get("has_more") == json!(true) {
                "yes"
            } else {
                "no"
            }
        ));
        if let Some(next) = page.get("next_offset") {
            text.push_str(&format!(" next_offset={next}"));
        }
        if let Some(total) = page.get("total") {
            text.push_str(&format!(" total={total}"));
        }
    }
    if output.meta.get("truncated") == Some(&json!(true)) {
        text.push_str("\n# truncated at output limit");
    }
    if let Some(Value::Array(warnings)) = output.meta.get("warnings") {
        for w in warnings {
            // One line per warning: Odoo access errors span several lines and would read as table rows.
            let message = w["message"].as_str().unwrap_or("");
            text.push_str(&format!(
                "\n# warning {}: {}",
                w["code"].as_str().unwrap_or(""),
                message
                    .replace('\\', "\\\\")
                    .replace('\n', "\\n")
                    .replace('\t', "\\t")
            ));
        }
    }
    text
}

fn from_error(error: OdxError) -> ToolError {
    let outcome = error.outcome();
    match error {
        OdxError::Locked => ToolError::new(ErrorCode::Locked, "Odx vault is locked", outcome),
        OdxError::Unauthorized | OdxError::ClientNotFound => ToolError::new(
            ErrorCode::Unauthenticated,
            "invalid, replaced or revoked client token",
            outcome,
        ),
        OdxError::Invalid(_) => ToolError::invalid("invalid input"),
        error @ OdxError::Validation { .. } => {
            let code = error.code();
            let params = error.ui_params();
            ToolError::invalid(error.to_string()).with_ui_error(code, params)
        }
        OdxError::EnvironmentNotFound => ToolError::new(
            ErrorCode::EnvironmentUnavailable,
            "environment unavailable to this client",
            outcome,
        ),
        OdxError::RuleDenied(rules) => ToolError::blocked("denied by environment policy", rules),
        OdxError::Denied => ToolError::new(
            ErrorCode::Forbidden,
            "denied by environment policy",
            outcome,
        ),
        OdxError::ApprovalUnavailable => ToolError::new(
            ErrorCode::ApprovalRevoked,
            "request no longer valid: revoked, expired or environment changed",
            outcome,
        ),
        OdxError::Uncertain(detail) => ToolError::new(
            ErrorCode::UncertainResult,
            match detail {
                Some(d) => format!(
                    "Odoo may have applied the write ({d}); no retry was attempted. Check its state before repeating"
                ),
                None => "Odoo may have applied the write; no retry was attempted. Check its state before repeating"
                    .into(),
            },
            outcome,
        ),
        OdxError::Persistence | OdxError::Io(_) | OdxError::Json(_) => ToolError::new(
            ErrorCode::AuditUnavailable,
            "could not record audit; nothing was sent to Odoo",
            outcome,
        ),
        OdxError::Capacity => ToolError::new(
            ErrorCode::CapacityExceeded,
            "capacity limit reached; retry later",
            outcome,
        ),
        OdxError::Remote(m) => ToolError::new(ErrorCode::UpstreamError, m, outcome),
        OdxError::AuthenticationRejected => ToolError::new(
            ErrorCode::UpstreamAuth,
            "Odoo rejected the environment credential",
            outcome,
        ),
        OdxError::SignInRequired => ToolError::new(
            ErrorCode::UpstreamAuth,
            "Odoo rejected the environment credential; the user must sign in again in Odx",
            outcome,
        ),
        OdxError::Network {
            kind: "timeout",
            message,
        } => ToolError::new(ErrorCode::UpstreamTimeout, message, outcome),
        OdxError::Network {
            kind: "proxy",
            message,
        } => ToolError::new(
            ErrorCode::UpstreamNetwork,
            format!("outbound proxy failure: {message}"),
            outcome,
        ),
        OdxError::Network { message, .. } => {
            ToolError::new(ErrorCode::UpstreamNetwork, message, outcome)
        }
        error @ OdxError::HttpStatus { .. } => {
            let (code, params) = (error.code(), error.ui_params());
            ToolError::new(ErrorCode::UpstreamError, error.to_string(), outcome)
                .with_ui_error(code, params)
        }
        OdxError::Upstream(m) => ToolError::new(ErrorCode::UpstreamNetwork, m, outcome),
        e @ OdxError::ResponseTooLarge { .. } => {
            ToolError::new(ErrorCode::OutputTooLarge, e.to_string(), outcome)
        }
        OdxError::UnlockFailed => ToolError::new(
            ErrorCode::ServiceUnavailable,
            "service unavailable",
            outcome,
        ),
    }
}
impl From<OdxError> for ToolError {
    fn from(error: OdxError) -> Self {
        from_error(error)
    }
}

pub(crate) fn not_found(message: impl Into<String>) -> ToolError {
    ToolError::new(ErrorCode::NotFound, message, Outcome::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_error_keeps_external_envelope_and_filters_desktop_parameters() {
        let error = OdxError::validation_with_params(
            "validation.rule.limit_reached",
            json!({ "limit": 128, "secret": "do-not-send" }),
            "legacy validation text",
        );
        let tool = from_error(error);
        assert_eq!(tool.code, "invalid_arguments");
        assert_eq!(tool.message, "legacy validation text");
        assert_eq!(tool.ui_code, Some("validation.rule.limit_reached"));
        assert_eq!(tool.ui_params, json!({ "limit": 128 }));
        assert_eq!(
            tool.envelope("request")["error"]["code"],
            "invalid_arguments"
        );
        assert!(tool.envelope("request").get("ui_code").is_none());
        assert!(!tool.envelope("request").to_string().contains("do-not-send"));

        let legacy = from_error(OdxError::Invalid("api_key=must-not-leak".into()));
        assert_eq!(legacy.message, "invalid input");
        assert!(
            !legacy
                .envelope("request")
                .to_string()
                .contains("must-not-leak")
        );
    }

    #[test]
    fn odoo_errors_carry_exception_kind_and_retryable() {
        let error = |code, message: &str, outcome| {
            ToolError::new(code, message, outcome).envelope("r")["error"].clone()
        };
        let e = error(
            ErrorCode::UpstreamError,
            "odoo.exceptions.ValidationError: El NIF no es válido: x",
            Outcome::Failed,
        );
        assert_eq!(
            e["details"],
            json!({"exception":"odoo.exceptions.ValidationError","kind":"validation","message":"El NIF no es válido: x"})
        );
        assert_eq!(e["retryable"], false);
        let e = error(
            ErrorCode::UpstreamError,
            "psycopg2.errors.SerializationFailure: could not serialize access",
            Outcome::Failed,
        );
        assert_eq!(
            (e["details"]["kind"].clone(), e["retryable"].clone()),
            (json!("concurrency"), json!(true))
        );
        assert_eq!(
            error(
                ErrorCode::UpstreamError,
                "KeyError: 'no_existe'",
                Outcome::Failed
            )["details"]["kind"],
            "invalid_request"
        );
        assert!(
            error(
                ErrorCode::UpstreamError,
                "Invalid field: x",
                Outcome::Failed
            )
            .get("details")
            .is_none()
        );
        assert_eq!(
            error(ErrorCode::UpstreamTimeout, "slow", Outcome::Failed)["retryable"],
            true
        );
        assert_eq!(
            error(ErrorCode::UpstreamTimeout, "slow", Outcome::Uncertain)["retryable"],
            false
        );
    }

    #[test]
    fn a_multi_line_warning_stays_on_its_footer_line() {
        let mut out = rows(1, 1);
        out.warn("soft", "Access denied\n\nAllowed groups:\n\t- Sales");
        let text = compact(&out);
        let footer = text
            .lines()
            .find(|l| l.starts_with("# warning soft"))
            .unwrap();
        assert!(
            footer.ends_with(r"Access denied\n\nAllowed groups:\n\t- Sales"),
            "{text}"
        );
        assert!(!text.lines().any(|l| l.starts_with("Allowed")), "{text}");
    }

    fn rows(n: usize, width: usize) -> ToolOutput {
        let data = (0..n)
            .map(|i| json!({"id": i, "name": "x".repeat(width), "active": false, "ref": null}))
            .collect();
        ToolOutput {
            data: Value::Array(data),
            meta: Map::new(),
            format: Format::Compact,
            trunc: 0,
        }
    }

    #[test]
    fn compact_tsv_keeps_types_and_escapes_cells() {
        let mut out = ToolOutput {
            data: json!([{"id": 1, "name": "a\tb\nc", "active": false, "n": 0, "x": null}]),
            meta: Map::new(),
            format: Format::Compact,
            trunc: 3,
        };
        out.page(50, 0);
        let text = render(&out).text;
        assert!(text.starts_with("id\tname\tactive\tn\tx\n1\ta\\tb…\tfalse\t0\tnull"));
        assert!(text.contains("more=no"));
    }

    #[test]
    fn page_uses_the_extra_row_only_to_detect_more() {
        let mut out = rows(3, 1);
        out.page(2, 10);
        assert_eq!(out.data.as_array().unwrap().len(), 2);
        assert_eq!(out.meta["page"]["next_offset"], 12);
    }

    #[test]
    fn oversized_output_drops_whole_rows_and_marks_continuation() {
        let mut out = rows(400, 2000);
        out.format = Format::Json;
        out.page(1000, 0);
        let (fitted, rendered) = fit(out).unwrap();
        let kept = fitted.data.as_array().unwrap().len();
        assert!(kept < 400 && kept > 0);
        assert!(rendered.size() <= MAX_OUTPUT);
        assert_eq!(fitted.meta["truncated"], true);
        assert_eq!(fitted.meta["page"]["next_offset"], kept);
        assert!(serde_json::from_str::<Value>(&rendered.text).is_ok());
    }

    fn text(data: Value, format: Format, trunc: usize) -> ToolOutput {
        ToolOutput {
            data,
            meta: Map::new(),
            format,
            trunc,
        }
    }

    #[test]
    fn trunc_counts_characters_and_never_splits_multibyte_or_escapes() {
        // Truncate whole 2-, 3- and 4-byte characters.
        assert_eq!(cell(&json!("ñ€😀ñ€😀"), 4), "ñ€😀ñ…");
        assert_eq!(
            cell(&json!("ñ€😀"), 3),
            "ñ€😀",
            "no marker at the exact limit"
        );
        assert_eq!(cell(&json!("ñ€😀"), 0), "ñ€😀");
        // Cut original characters, never TSV escapes.
        assert_eq!(cell(&json!("a\tb"), 2), "a\\t…");
        assert_eq!(cell(&json!("a\\b"), 2), "a\\\\…");
        assert_eq!(cell(&json!("é\nfin"), 2), "é\\n…");
        // Truncate arrays and objects as text; preserve numbers and booleans.
        assert_eq!(cell(&json!([1, "ç", 3]), 4), "[1,\"…");
        assert_eq!(cell(&json!(u64::MAX), 3), u64::MAX.to_string());
        assert_eq!(cell(&json!(-1.5e300), 3), json!(-1.5e300).to_string());
        assert_eq!(cell(&json!(false), 1), "false");
    }

    #[test]
    fn json_ignores_trunc_and_keeps_rare_types() {
        let data = json!([{"id": 1, "name": "ñ".repeat(500), "f": false, "z": 0, "e": "",
                           "n": null, "big": u64::MAX, "neg": -0.0, "o": {"a": [{"b": "😀"}]}}]);
        let rendered = render(&text(data.clone(), Format::Json, 200));
        let parsed: Value = serde_json::from_str(&rendered.text).unwrap();
        assert_eq!(parsed["data"], data);
        assert_eq!(rendered.structured.unwrap()["data"], data);
        assert!(parsed.get("meta").is_none(), "no truncation to mark");
    }

    #[test]
    fn byte_limit_counts_utf8_bytes_and_keeps_whole_rows() {
        // Character counts fit, byte counts do not: emoji use 4 bytes.
        let data = (0..100)
            .map(|i| json!({"id": i, "name": "😀".repeat(1000)}))
            .collect();
        let mut out = text(Value::Array(data), Format::Compact, 0);
        out.page(1000, 0);
        assert!(compact(&out).chars().count() < MAX_OUTPUT && compact(&out).len() > MAX_OUTPUT);
        let (fitted, rendered) = fit(out).unwrap();
        let kept = fitted.data.as_array().unwrap().len();
        assert!(kept > 0 && kept < 100);
        assert!(rendered.text.len() <= MAX_OUTPUT);
        assert_eq!(fitted.meta["truncated"], true);
        assert_eq!(
            fitted.meta["page"],
            json!({"limit": 1000, "offset": 0, "returned": kept, "has_more": true, "next_offset": kept})
        );
        // Preserve whole rows plus header and pagination/truncation footer.
        let lines: Vec<&str> = rendered.text.lines().collect();
        assert_eq!(lines.len(), 1 + kept + 2);
        assert!(
            lines[1..=kept]
                .iter()
                .all(|l| l.ends_with(&"😀".repeat(1000)))
        );
        assert!(rendered.text.contains(&format!("next_offset={kept}")));
        assert!(rendered.text.ends_with("# truncated at output limit"));
    }

    #[test]
    fn mcp_json_counts_both_representations() {
        // ~150 KiB per representation; one fits, both do not.
        let data = (0..150)
            .map(|i| json!({"id": i, "name": "€".repeat(340)}))
            .collect();
        let mut out = text(Value::Array(data), Format::Json, 200);
        out.page(1000, 0);
        let single = out.envelope().to_string().len();
        assert!(single < MAX_OUTPUT && 2 * single > MAX_OUTPUT);
        let (fitted, rendered) = fit(out).unwrap();
        assert!(rendered.size() <= MAX_OUTPUT);
        assert_eq!(fitted.meta["truncated"], true);
        let kept = fitted.data.as_array().unwrap().len();
        assert_eq!(fitted.meta["page"]["next_offset"], kept);
        assert_eq!(
            serde_json::from_str::<Value>(&rendered.text).unwrap(),
            rendered.structured.unwrap()
        );
    }

    #[test]
    fn oversized_multibyte_scalar_is_an_explicit_error() {
        // Oversized indivisible text returns an error instead of corrupting UTF-8 or hiding data loss.
        let out = text(json!("€".repeat(MAX_OUTPUT / 3 + 1)), Format::Compact, 0);
        assert_eq!(fit(out).unwrap_err().code, "output_too_large");
    }

    #[test]
    fn oversized_scalar_is_an_explicit_error() {
        let out = ToolOutput {
            data: json!("y".repeat(MAX_OUTPUT + 1)),
            meta: Map::new(),
            format: Format::Compact,
            trunc: 0,
        };
        assert_eq!(fit(out).unwrap_err().code, "output_too_large");
    }

    #[test]
    fn size_counts_json_escaping_of_control_characters() {
        let rendered = Rendered {
            text: "\u{1}".repeat(1000),
            structured: None,
        };
        assert_eq!(rendered.size(), 6 * 1000 + 2);
    }
}
