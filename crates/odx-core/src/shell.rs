//! Desktop admin Shell. Explicit write confirmation replaces approval; read-only environments still deny writes. Shares limits, revision checks, redaction and audit.
use crate::ErrorCode;
use crate::{
    clients::Capability,
    error::{OdxError, Result},
    execution::{Core, Upstream},
    output::{Outcome, ToolError},
    policed::CallSpec,
    tools::registry::{Target, is_read_method},
};
use chrono::{DateTime, Utc};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::time::Instant;

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ShellCall {
    pub environment_id: String,
    pub model: String,
    pub method: String,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "unknown[]"))]
    #[cfg_attr(test, ts(optional))]
    pub args: Vec<Value>,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    #[cfg_attr(test, ts(optional))]
    pub kwargs: Map<String, Value>,
    /// Shell session context overrides global and environment context.
    #[serde(default)]
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    #[cfg_attr(test, ts(optional))]
    pub context: Map<String, Value>,
    /// The human confirmed the displayed write.
    #[serde(default)]
    pub confirmed: bool,
    /// An MCP client ran this through `terminal_run`: its grant is checked and the audit names it.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub client_id: Option<String>,
    /// That client's token revision when it asked; a replaced token voids the request.
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<u32>"))]
    #[cfg_attr(test, ts(optional))]
    pub client_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ShellResult {
    #[cfg_attr(test, ts(type = "unknown"))]
    pub data: Value,
    pub write: bool,
    #[cfg_attr(test, ts(as = "u32"))]
    pub upstream_ms: u64,
    pub upstream_bytes: usize,
}

/// Commands persisted between sessions in the encrypted vault.
/// Longest command accepted by the terminal tool and recorded in history, in bytes.
const HISTORY_LIMIT: usize = 500;
pub(crate) const MAX_COMMAND: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct HistoryEntry {
    pub at: DateTime<Utc>,
    /// Connected environment name when the command ran, if any.
    pub environment: Option<String>,
    pub command: String,
}

pub(crate) fn history(
    connection: &rusqlite::Connection,
) -> crate::error::Result<Vec<HistoryEntry>> {
    let mut statement =
        connection.prepare("SELECT at,environment,command FROM shell_history ORDER BY id")?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?)))?;
    rows.map(|row| {
        let (at, environment, command) = row?;
        Ok(HistoryEntry {
            at: DateTime::from_timestamp_micros(at).ok_or(OdxError::Persistence)?,
            environment,
            command,
        })
    })
    .collect()
}
/// One row per command; skip consecutive duplicates in the same environment.
pub(crate) fn add_history(
    tx: &rusqlite::Transaction<'_>,
    command: &str,
    environment: Option<String>,
) -> crate::error::Result<()> {
    insert_history(
        tx,
        &HistoryEntry {
            at: Utc::now(),
            environment,
            command: command.into(),
        },
    )
}
/// Insert within count/size limits; also used by migration.
pub(crate) fn insert_history(
    tx: &rusqlite::Transaction<'_>,
    entry: &HistoryEntry,
) -> crate::error::Result<()> {
    let command = entry.command.trim();
    if command.is_empty() || command.len() > MAX_COMMAND {
        return Ok(());
    }
    let repeated = tx
        .query_row(
            "SELECT command=?1 AND environment IS ?2 FROM shell_history ORDER BY id DESC LIMIT 1",
            rusqlite::params![command, entry.environment],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    if repeated {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO shell_history(at,environment,command) VALUES(?1,?2,?3)",
        rusqlite::params![entry.at.timestamp_micros(), entry.environment, command],
    )?;
    tx.execute(
        "DELETE FROM shell_history WHERE id NOT IN (SELECT id FROM shell_history ORDER BY id DESC LIMIT ?1)",
        [HISTORY_LIMIT as i64],
    )?;
    Ok(())
}

/// Saved Shell output stays well under the 16 MiB configuration limit.
pub(crate) const MAX_SHELL_SESSIONS: usize = 8 * 1024 * 1024;

fn read_sessions(database: &crate::database::Database) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    let data = database
        .lock()?
        .query_row("SELECT data FROM shell_sessions WHERE id=1", [], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .optional()?;
    data.map(|bytes| String::from_utf8(bytes).map_err(|_| OdxError::Persistence))
        .transpose()
}
fn write_sessions(database: &crate::database::Database, data: &str) -> Result<()> {
    if data.len() > MAX_SHELL_SESSIONS {
        return Err(OdxError::validation(
            "validation.shell.sessions_too_large",
            "shell sessions exceed 8 MiB",
        ));
    }
    database.transaction(|tx| {
        tx.execute(
            "INSERT INTO shell_sessions(id,data) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
            [data.as_bytes()],
        )?;
        Ok(())
    })
}

impl crate::vault::Vault {
    /// Shell history uses its own table without rewriting configuration.
    pub(crate) fn shell_history(&self) -> Result<Vec<HistoryEntry>> {
        crate::database::blocking(|| history(&*self.database.lock()?))
    }
    pub(crate) fn shell_history_add(
        &self,
        command: &str,
        environment: Option<String>,
    ) -> Result<()> {
        crate::database::blocking(|| {
            self.database
                .transaction(|tx| add_history(tx, command, environment))
        })
    }
    /// Saved Shell tabs as the desktop serialized them; `None` before the first save.
    #[cfg(test)]
    pub(crate) fn shell_sessions(&self) -> Result<Option<String>> {
        crate::database::blocking(|| read_sessions(&self.database))
    }
    #[cfg(test)]
    pub(crate) fn shell_sessions_save(&self, data: &str) -> Result<()> {
        crate::database::blocking(|| write_sessions(&self.database, data))
    }
    pub(crate) fn shell_history_clear(&self) -> Result<()> {
        crate::database::blocking(|| {
            self.database.transaction(|tx| {
                tx.execute("DELETE FROM shell_history", [])?;
                Ok(())
            })
        })
    }
}

impl Core {
    pub async fn shell_history(&self) -> crate::error::Result<Vec<HistoryEntry>> {
        let s = self.inner.lock().await;
        s.vault()?.shell_history()
    }
    /// Add a command, skipping consecutive duplicates and oversized input.
    pub async fn shell_history_add(
        &self,
        command: &str,
        environment: Option<String>,
    ) -> crate::error::Result<()> {
        let s = self.inner.lock().await;
        s.vault()?.shell_history_add(command, environment)
    }
    /// The database handle and session are taken under the lock; the I/O runs without it.
    async fn sessions_handle(
        &self,
    ) -> crate::error::Result<(std::sync::Arc<crate::database::Database>, u64)> {
        let s = self.inner.lock().await;
        Ok((s.vault()?.database.clone(), s.session))
    }
    /// A lock or replacement meanwhile reports Locked; the write then went to the original vault only.
    async fn sessions_current(&self, session: u64) -> crate::error::Result<()> {
        let s = self.inner.lock().await;
        if s.session != session {
            return Err(OdxError::Locked);
        }
        s.vault().map(|_| ())
    }
    pub async fn shell_sessions(&self) -> crate::error::Result<Option<String>> {
        let (database, session) = self.sessions_handle().await?;
        let data = tokio::task::spawn_blocking(move || read_sessions(&database))
            .await
            .map_err(|_| OdxError::Persistence)??;
        self.sessions_current(session).await?;
        Ok(data)
    }
    pub async fn shell_sessions_save(&self, data: &str) -> crate::error::Result<()> {
        let (database, session) = self.sessions_handle().await?;
        let data = data.to_owned();
        tokio::task::spawn_blocking(move || write_sessions(&database, &data))
            .await
            .map_err(|_| OdxError::Persistence)??;
        self.sessions_current(session).await
    }
    pub async fn shell_history_clear(&self) -> crate::error::Result<()> {
        let s = self.inner.lock().await;
        s.vault()?.shell_history_clear()
    }
    pub async fn shell_call(&self, call: ShellCall) -> Result<ShellResult, ToolError> {
        self.shell_call_via(call, None).await
    }
    /// The Terminal's path for a call made on behalf of a plugin, which the audit names.
    pub(crate) async fn shell_call_via(
        &self,
        call: ShellCall,
        via: Option<&str>,
    ) -> Result<ShellResult, ToolError> {
        if !crate::tools::args::valid_model(&call.model) {
            return Err(ToolError::invalid(format!("invalid model: {}", call.model)));
        }
        if !crate::tools::args::valid_method(&call.method) {
            return Err(ToolError::invalid(format!(
                "method not allowed: {} (private methods are not exposed)",
                call.method
            )));
        }
        if call.kwargs.contains_key("context") && !call.context.is_empty() {
            return Err(ToolError::invalid(
                "set context in the session or kwargs.context, not both",
            ));
        }
        // Every method outside the read catalog is a potential write.
        let write = !is_read_method(&call.method);
        let actor = call.client_id.clone();
        let (env, global, session) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            // The app already limits agents to their grant; the core checks again, as for any client call.
            if let Some(client_id) = &actor {
                let grant = v
                    .data()
                    .clients
                    .iter()
                    .find(|g| {
                        &g.id == client_id && !g.revoked && Some(g.revision) == call.client_revision
                    })
                    .ok_or(OdxError::Unauthorized)?;
                let in_scope =
                    grant.all_environments || grant.environment_ids.contains(&call.environment_id);
                let capability = if write {
                    Capability::OdooWriteRequest
                } else {
                    Capability::OdooRead
                };
                if !in_scope || !grant.capabilities.contains(&capability) {
                    return Err(ToolError::new(
                        ErrorCode::Forbidden,
                        "the client may not run this in that environment",
                        Outcome::NotSent,
                    ));
                }
            }
            let env = v.data().connection_environment(&call.environment_id)?;
            (env, v.data().global_context.clone(), s.session)
        };
        let mut kwargs = call.kwargs;
        let call_context = match kwargs.remove("context") {
            Some(Value::Object(ctx)) => ctx,
            Some(_) => return Err(ToolError::invalid("kwargs.context must be an object")),
            None => call.context,
        };
        let target = Target {
            env,
            global,
            session,
        };
        let call_context = Value::Object(call_context);
        if write && !call.confirmed {
            // The user confirms what will be sent: the context plugins and settings add included.
            let (context, context_rules) = self
                .effective_context(
                    &target.env,
                    &target.global,
                    &call_context,
                    &call.model,
                    &call.method,
                )
                .await?;
            return Err(ToolError::new(
                ErrorCode::ConfirmationRequired,
                "write requires confirmation",
                Outcome::NotSent,
            )
            .with_ui_error(
                ErrorCode::ConfirmationRequired.as_str(),
                serde_json::json!({
                    "context": context.to_string(),
                    "context_rules": context_rules.join(", "),
                }),
            ));
        }
        let call_args = call.args;
        let started = Instant::now();
        let (data, bytes) = self
            .policed_call(
                CallSpec {
                    actor: actor.as_deref(),
                    target: &target,
                    model: &call.model,
                    method: &call.method,
                    args: Box::new(move |_| Value::Array(call_args.clone())),
                    kwargs,
                    call_context: &call_context,
                    max_response: crate::odoo::jsonrpc::MAX_RESPONSE,
                    write,
                    via,
                },
                &mut Upstream::start(),
            )
            .await?;
        Ok(ShellResult {
            data,
            write,
            upstream_ms: started.elapsed().as_millis() as u64,
            upstream_bytes: bytes,
        })
    }
}
