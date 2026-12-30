//! One sign-in after another over several environments.
use super::*;

impl Core {
    /// Run credential flows sequentially for multiple environments, skipping failures without stopping
    /// the rest, honouring `cancel` mid-run, and writing a single Activity record for the whole batch.
    pub async fn run_credential_batch(
        &self,
        environment_ids: &[String],
        driver: Option<&dyn BrowserFlowDriver>,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_progress: impl Fn(BatchSignInProgress) + Send + Sync,
    ) -> Result<BatchSignInReport> {
        self.run_credential_batch_internal(environment_ids, driver, None, cancel, on_progress)
            .await
    }

    /// Test helper: batch sign-in with a custom `reqwest::Client`.
    #[doc(hidden)]
    pub async fn run_credential_batch_with_client(
        &self,
        environment_ids: &[String],
        driver: Option<&dyn BrowserFlowDriver>,
        http_client: reqwest::Client,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_progress: impl Fn(BatchSignInProgress) + Send + Sync,
    ) -> Result<BatchSignInReport> {
        self.run_credential_batch_internal(
            environment_ids,
            driver,
            Some(http_client),
            cancel,
            on_progress,
        )
        .await
    }

    async fn run_credential_batch_internal(
        &self,
        environment_ids: &[String],
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_progress: impl Fn(BatchSignInProgress) + Send + Sync,
    ) -> Result<BatchSignInReport> {
        // Deduplicate requested IDs preserving user order.
        let mut unique_ids = Vec::with_capacity(environment_ids.len());
        let mut seen = std::collections::HashSet::new();
        for id in environment_ids {
            let trimmed = id.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                unique_ids.push(trimmed.to_owned());
            }
        }
        if unique_ids.is_empty() {
            return Err(OdxError::validation(
                "validation.environment.batch_sign_in_empty",
                "no environments selected for batch sign-in",
            ));
        }

        // Resolve initial names and verify the vault is unlocked.
        let (targets, session): (Vec<(String, String, bool)>, u64) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let list = unique_ids
                .iter()
                .map(|id| match v.data().environment(id) {
                    Ok(env) => (
                        env.id.clone(),
                        env.name.clone(),
                        env.credential_provider.is_some(),
                    ),
                    Err(_) => (id.clone(), id.clone(), false),
                })
                .collect();
            (list, s.session)
        };

        let total = targets.len() as u32;
        let operation = "credentials:batch";
        let mut audit = self
            .log_as(
                None,
                "",
                operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "total": total,
                    "environments": targets
                        .iter()
                        .map(|(id, name, _)| serde_json::json!({ "id": id, "name": name }))
                        .collect::<Vec<_>>(),
                })),
            )
            .await?;

        let mut items = Vec::with_capacity(targets.len());
        let mut succeeded: u32 = 0;
        let mut failed: u32 = 0;
        let mut skipped: u32 = 0;
        let mut cancelled = false;

        for (index, (env_id, env_name, has_provider)) in targets.into_iter().enumerate() {
            let vault_locked = {
                let s = self.inner.lock().await;
                s.session != session || s.vault.is_none()
            };
            if cancelled || *cancel.borrow() || vault_locked {
                cancelled = true;
                items.push(BatchSignInItem {
                    environment_id: env_id,
                    environment_name: env_name,
                    status: BatchSignInStatus::Cancelled,
                    error_code: None,
                    expires_at: None,
                });
                continue;
            }

            on_progress(BatchSignInProgress {
                index: index as u32,
                total,
                environment_id: env_id.clone(),
                environment_name: env_name.clone(),
            });

            if !has_provider {
                skipped += 1;
                items.push(BatchSignInItem {
                    environment_id: env_id,
                    environment_name: env_name,
                    status: BatchSignInStatus::Skipped,
                    error_code: Some("validation.environment.credential_provider_missing".into()),
                    expires_at: None,
                });
                continue;
            }

            match self
                .sign_in_unrecorded(&env_id, driver, custom_client.clone(), cancel.clone())
                .await
            {
                Ok(outcome) => {
                    succeeded += 1;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Succeeded,
                        error_code: None,
                        expires_at: outcome.expires_at,
                    });
                }
                Err(OdxError::Locked) => {
                    cancelled = true;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Cancelled,
                        error_code: Some(OdxError::Locked.code().to_owned()),
                        expires_at: None,
                    });
                }
                Err(err) if *cancel.borrow() => {
                    cancelled = true;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Cancelled,
                        error_code: Some(err.code().to_owned()),
                        expires_at: None,
                    });
                }
                Err(err) => {
                    failed += 1;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Failed,
                        error_code: Some(err.code().to_owned()),
                        expires_at: None,
                    });
                }
            }
        }

        let report = BatchSignInReport {
            items,
            succeeded,
            failed,
            skipped,
            cancelled,
        };

        let audit_outcome = if cancelled {
            AuditOutcome::Cancelled
        } else if failed > 0 {
            AuditOutcome::Failed
        } else {
            AuditOutcome::Succeeded
        };
        audit.finish(
            &Environment::default(),
            Ok(&serde_json::json!({
                "succeeded": report.succeeded,
                "failed": report.failed,
                "skipped": report.skipped,
                "cancelled": report.cancelled,
                "items": report.items,
            })),
        );
        let _ = self
            .log_outcome_as(audit, None, "", operation, audit_outcome)
            .await;

        Ok(report)
    }
}
