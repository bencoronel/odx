// Every Tauri command, once: main.rs registers them and build.rs grants them per window
// (capabilities/*.json). `for_each_command!(m)` calls `m!` with all their names.
macro_rules! for_each_command {
    ($m:ident) => {
        $m! {
            desktop_ready,
            desktop_set_texts,
            agent_setup,
            agent_install,
            desktop_take_approval,
            desktop_take_page,
            agent_take,
            table_window_open,
            window_keep_above,
            window_keep_above_supported,
            table_window_take,
            agent_reply,
            desktop_restore,
            desktop_suspend,
            desktop_cancel_suspend,
            desktop_flushed,
            window_present,
            context_get,
            context_set,
            headers_get,
            headers_set,
            proxies_get,
            proxy_save,
            proxy_delete,
            proxy_test,
            tag_colors_get,
            tag_color_set,
            proxy_default_set,
            environment_proxy_get,
            environment_proxy_set,
            vault_status,
            vault_create,
            vault_unlock,
            vault_change_password,
            vault_lock,
            vault_reset,
            backups_get,
            backups_local,
            backup_settings_set,
            backup_now,
            backup_restore,
            path_pick,
            upload_folders_get,
            upload_folders_set,
            service_status,
            mcp_disconnect,
            activity_list,
            activity_detail,
            activity_undo_preview,
            activity_undo,
            shell_call,
            shell_history_list,
            shell_history_add,
            shell_history_clear,
            shell_export,
            log_error,
            log_export,
            shell_sessions_load,
            shell_sessions_save,
            environments_list,
            environment_save,
            environment_update,
            environment_clone,
            environment_delete,
            environment_write_mode,
            environment_check,
            environment_facts_get,
            environment_health_checks,
            environment_facts_cached,
            environment_sign_in,
            environment_sign_in_cancel,
            environments_sign_in_batch,
            environments_sign_in_batch_cancel,
            environment_check_draft,
            environment_databases,
            environment_tags_set,
            environment_notes_set,
            environment_organization_set,
            environment_favicon_page,
            environment_favicon_image,
            environment_open_url,
            updates_open_releases,
            clients_list,
            client_update,
            approvals_list,
            approval_decide,
            rules_list,
            rule_save,
            rule_delete,
            rule_packs_list,
            rule_pack_set_enabled,
            views_list,
            view_save,
            view_delete,
            view_run,
            dashboards_list,
            dashboard_save,
            dashboard_delete,
            dashboard_run_widget,
            dashboard_artifact_query,
            dashboard_param_options,
            dashboard_revisions,
            dashboard_restore_revision,
            dashboards_deleted,
            dashboard_models,
            dashboard_fields,
            open_external,
            artifact_document,
            themes_list,
            theme_save,
            theme_delete,
            plugins_list,
            plugin_save,
            plugin_delete,
            plugin_enable,
            plugin_query,
            plugin_write,
            plugin_storage_get,
            plugin_storage_set,
            plugin_fetch,
            plugin_secret_names,
            plugin_secrets_set,
            plugin_emit,
            plugin_event_run,
            plugin_event_decline,
            plugin_events_view,
            plugin_events_clear,
            plugin_event_route_set,
            plugin_event_route_delete,
            plugin_clear_credential_profile,
            plugin_report_health_check,
            plugin_report_fact,
            plugin_links_resolve,
            plugin_links_resolve_all,
            plugin_source_fetch,
            plugin_source_diff,
            plugin_source_apply,
            plugin_log,
            plugin_fields,
            plugin_notify,
            plugin_open,
            plugin_call,
            plugin_code_updates,
            plugin_revisions,
            plugin_restore,
            plugin_save_file,
            desktop_status,
            desktop_restart,
            settings_get,
            settings_save,
            mcp_json_get,
            mcp_json_set,
            code_mode_get,
            code_mode_set
        }
    };
}

#[cfg(test)]
mod tests {
    macro_rules! names {
        ($($command:ident),* $(,)?) => {
            [$(stringify!($command)),*]
        };
    }
    /// App command names a capability allows (`allow-foo-bar` → `foo_bar`); plugin permissions skipped.
    fn allowed(capability: &str) -> Vec<String> {
        let json: serde_json::Value = serde_json::from_str(capability).unwrap();
        let mut names: Vec<String> = json["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str()?.strip_prefix("allow-"))
            .map(|p| p.replace('-', "_"))
            .collect();
        names.sort();
        names
    }
    #[test]
    fn the_main_window_gets_every_command_and_table_windows_a_subset() {
        let mut all: Vec<String> = for_each_command!(names)
            .iter()
            .map(|c| c.to_string())
            .collect();
        all.sort();
        assert_eq!(allowed(include_str!("../capabilities/main.json")), all);
        for command in allowed(include_str!("../capabilities/table.json")) {
            assert!(all.contains(&command), "{command}");
        }
    }
    /// Table windows never get commands that write or administer configuration.
    #[test]
    fn table_windows_cannot_write_or_administer() {
        const DENIED: &[&str] = &[
            "vault_status",
            "vault_create",
            "vault_unlock",
            "vault_change_password",
            "vault_lock",
            "vault_reset",
            "backups_get",
            "backups_local",
            "backup_settings_set",
            "backup_now",
            "backup_restore",
            "path_pick",
            "plugin_emit",
            "plugin_event_run",
            "plugin_event_decline",
            "plugin_events_view",
            "plugin_events_clear",
            "plugin_event_route_set",
            "plugin_event_route_delete",
            "upload_folders_get",
            "upload_folders_set",
            "environment_notes_set",
            "activity_undo_preview",
            "activity_undo",
            "environment_save",
            "environment_update",
            "environment_clone",
            "environment_delete",
            "environment_write_mode",
            "environment_sign_in",
            "environment_sign_in_cancel",
            "environments_sign_in_batch",
            "environments_sign_in_batch_cancel",
            "plugin_clear_credential_profile",
            "plugin_report_health_check",
            "plugin_report_fact",
            "environment_facts_get",
            "environment_health_checks",
            "environment_facts_cached",
            "plugin_links_resolve",
            "plugin_links_resolve_all",
            "plugin_source_fetch",
            "plugin_source_diff",
            "plugin_source_apply",
            "environment_tags_set",
            "environment_organization_set",
            "environment_proxy_set",
            "environment_open_url",
            "rule_save",
            "rule_delete",
            "rules_list",
            "rule_packs_list",
            "rule_pack_set_enabled",
            "approval_decide",
            "approvals_list",
            "view_save",
            "view_delete",
            "view_run",
            "client_update",
            "settings_save",
            "mcp_json_set",
            "code_mode_set",
            "agent_install",
            "agent_reply",
            "proxy_save",
            "proxy_delete",
            "proxy_default_set",
            "context_set",
            "headers_set",
            "tag_color_set",
            "mcp_disconnect",
            "desktop_restart",
            "shell_history_add",
            "shell_history_clear",
            "shell_sessions_save",
            "table_window_open",
        ];
        let table = allowed(include_str!("../capabilities/table.json"));
        for command in DENIED {
            assert!(
                !table.iter().any(|c| c == command),
                "table.json grants {command}"
            );
        }
    }
    /// Credential flow login windows (`cred-flow-*`) must match no capability file and get zero Tauri IPC access.
    #[test]
    fn credential_flow_windows_have_no_capabilities() {
        for raw in [
            include_str!("../capabilities/main.json"),
            include_str!("../capabilities/table.json"),
        ] {
            let json: serde_json::Value = serde_json::from_str(raw).unwrap();
            let windows = json["windows"].as_array().unwrap();
            for pattern in windows.iter().filter_map(|w| w.as_str()) {
                assert!(
                    pattern != "*" && !pattern.starts_with("cred-flow"),
                    "capability grants access to credential flow windows: {pattern}"
                );
            }
            assert!(
                json.get("remote").is_none(),
                "no capability should grant IPC to remote origins"
            );
        }
    }
}
