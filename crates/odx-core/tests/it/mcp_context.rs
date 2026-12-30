//! Integration tests for plugin MCP context: static resources and prompt templates over the MCP
//! transport, strict environment filtering, disabling hides context, and fields/models hints.
use crate::support;
use odx_core::{Capability, ClientScope, Core, transports::mcp::McpConnection};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";

async fn request(
    conn: &McpConnection,
    rx: &mut mpsc::Receiver<Value>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let mut params = params.as_object().cloned().unwrap_or_default();
    params.insert(
        "_meta".into(),
        json!({
            META_VERSION: "2026-07-28",
            META_CAPABILITIES: {},
        }),
    );
    let message = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": Value::Object(params),
    });
    conn.on_message(message.to_string().as_bytes()).await;
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("reply within deadline")
        .expect("channel open")
}

fn private_cache(reply: &Value) {
    assert!(reply["result"]["ttlMs"].is_u64(), "{reply}");
    assert_eq!(reply["result"]["cacheScope"], "private", "{reply}");
}

async fn client_for(core: &Arc<Core>, label: &str, scope: ClientScope) -> odx_core::ClientIdentity {
    let issued = core
        .create_client(label, scope, vec![Capability::OdooRead])
        .await
        .unwrap();
    core.authenticate_client(&issued.token).await.unwrap()
}

#[tokio::test]
async fn mcp_resources_and_prompts_are_static_filtered_and_hidden_when_disabled() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env_a = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    let env_b = core
        .save_environment(support::draft("B", &sim.url))
        .await
        .unwrap();
    let client_a = client_for(&core, "agent-a", ClientScope::Only(vec![env_a.id.clone()])).await;
    let client_b = client_for(&core, "agent-b", ClientScope::Only(vec![env_b.id.clone()])).await;
    let client_all = client_for(&core, "agent-all", ClientScope::All).await;

    let draft: odx_core::PluginDraft = serde_json::from_value(json!({
        "name": "Example Context",
        "html": "<p>Context</p>",
        "permissions": ["mcp_context"],
        "resources": [
            {
                "slug": "guides/partner",
                "name": "Contact guide",
                "description": "How res.partner records work",
                "mime_type": "text/markdown",
                "model": "res.partner",
                "content": "# Contacts\n\nres.partner guide."
            },
            {
                "slug": "json/b-only",
                "name": "Only B",
                "description": "Scoped to B",
                "mime_type": "application/json",
                "environments": ["B"],
                "content": "{\"env\":\"B\"}"
            }
        ],
        "prompts": [
            {
                "name": "review_order",
                "description": "Review a sale.order",
                "model": "sale.order",
                "arguments": [
                    { "name": "environment", "description": "Environment name", "required": true },
                    { "name": "focus", "description": "Optional focus", "required": false }
                ],
                "template": "Review sale.order in {{environment}} ({{focus}})."
            },
            {
                "name": "b_only",
                "description": "Scoped to B",
                "environments": ["B"],
                "template": "Only B"
            }
        ]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft.clone()).await.unwrap();
    assert!(!plugin.enabled);
    // Environment names resolve to ids on save.
    assert!(plugin.resources[1].environments == vec![env_b.id.clone()]);

    // Disabled plugins expose nothing.
    assert!(core.mcp_resources(&client_all).await.unwrap().is_empty());
    assert!(core.mcp_prompts(&client_all).await.unwrap().is_empty());
    let disabled_uri = format!("odx://plugin/{}/guides/partner", plugin.id);
    assert!(
        core.mcp_read_resource(&client_all, &disabled_uri)
            .await
            .is_err()
    );

    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    // Environment filtering by intersection of client scope and resource/prompt scope.
    let resources_a = core.mcp_resources(&client_a).await.unwrap();
    assert_eq!(resources_a.len(), 1, "{resources_a:?}");
    assert_eq!(resources_a[0].uri, disabled_uri);
    assert_eq!(resources_a[0].name, "Contact guide");
    assert_eq!(resources_a[0].mime_type, "text/markdown");
    let resources_b = core.mcp_resources(&client_b).await.unwrap();
    assert_eq!(resources_b.len(), 2, "{resources_b:?}");
    assert!(resources_b.iter().any(|r| r.uri.ends_with("/json/b-only")));
    assert_eq!(core.mcp_resources(&client_all).await.unwrap().len(), 2);

    let content = core
        .mcp_read_resource(&client_a, &disabled_uri)
        .await
        .unwrap();
    assert_eq!(content.uri, disabled_uri);
    assert_eq!(content.mime_type, "text/markdown");
    assert_eq!(content.text, "# Contacts\n\nres.partner guide.");
    let b_only_uri = format!("odx://plugin/{}/json/b-only", plugin.id);
    assert!(
        core.mcp_read_resource(&client_a, &b_only_uri)
            .await
            .is_err(),
        "client scoped to A cannot read a B-only resource"
    );
    assert_eq!(
        core.mcp_read_resource(&client_b, &b_only_uri)
            .await
            .unwrap()
            .text,
        "{\"env\":\"B\"}"
    );
    // Traversal and non-plugin URIs are refused.
    assert!(
        core.mcp_read_resource(
            &client_all,
            &format!("odx://plugin/{}/../secret", plugin.id)
        )
        .await
        .is_err()
    );
    assert!(
        core.mcp_read_resource(&client_all, "odx://other/x")
            .await
            .is_err()
    );

    let prompts_a = core.mcp_prompts(&client_a).await.unwrap();
    assert_eq!(prompts_a.len(), 1, "{prompts_a:?}");
    let prompt_name = format!("plugin.{}.review_order", plugin.id);
    assert_eq!(prompts_a[0].name, prompt_name);
    assert_eq!(prompts_a[0].arguments.len(), 2);
    assert!(prompts_a[0].arguments[0].required);
    assert_eq!(core.mcp_prompts(&client_b).await.unwrap().len(), 2);
    assert_eq!(core.mcp_prompts(&client_all).await.unwrap().len(), 2);

    let rendered = core
        .mcp_get_prompt(
            &client_a,
            &prompt_name,
            Some(serde_json::Map::from_iter([(
                "environment".to_string(),
                json!("Production"),
            )])),
        )
        .await
        .unwrap();
    assert_eq!(rendered.description, "Review a sale.order");
    assert_eq!(rendered.text, "Review sale.order in Production ().");
    assert!(
        core.mcp_get_prompt(&client_a, &prompt_name, None)
            .await
            .is_err(),
        "required argument missing"
    );
    let b_prompt = format!("plugin.{}.b_only", plugin.id);
    assert!(
        core.mcp_get_prompt(&client_a, &b_prompt, None)
            .await
            .is_err()
    );
    assert_eq!(
        core.mcp_get_prompt(&client_b, &b_prompt, None)
            .await
            .unwrap()
            .text,
        "Only B"
    );

    // MCP transport: capabilities and resources/list, resources/read, prompts/list, prompts/get.
    let (tx, mut rx) = mpsc::channel(64);
    let conn = McpConnection::new(core.clone(), client_a.clone(), tx);
    let discover = request(&conn, &mut rx, 1, "server/discover", json!({})).await;
    assert_eq!(
        discover["result"]["capabilities"]["resources"]["listChanged"],
        false
    );
    assert_eq!(
        discover["result"]["capabilities"]["prompts"]["listChanged"],
        false
    );

    let listed = request(&conn, &mut rx, 2, "resources/list", json!({})).await;
    private_cache(&listed);
    let list = listed["result"]["resources"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["uri"], disabled_uri);
    assert_eq!(list[0]["name"], "Contact guide");
    assert_eq!(list[0]["description"], "How res.partner records work");
    assert_eq!(list[0]["mimeType"], "text/markdown");

    let read = request(
        &conn,
        &mut rx,
        3,
        "resources/read",
        json!({"uri": disabled_uri}),
    )
    .await;
    private_cache(&read);
    assert_eq!(read["result"]["contents"][0]["uri"], disabled_uri);
    assert_eq!(read["result"]["contents"][0]["mimeType"], "text/markdown");
    assert_eq!(
        read["result"]["contents"][0]["text"],
        "# Contacts\n\nres.partner guide."
    );
    let denied = request(
        &conn,
        &mut rx,
        4,
        "resources/read",
        json!({"uri": b_only_uri}),
    )
    .await;
    assert!(denied.get("error").is_some(), "{denied}");
    assert_eq!(denied["error"]["code"], -32602);

    let prompts = request(&conn, &mut rx, 5, "prompts/list", json!({})).await;
    private_cache(&prompts);
    let prompts = prompts["result"]["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["name"], prompt_name);
    assert_eq!(prompts[0]["description"], "Review a sale.order");
    assert_eq!(
        prompts[0]["arguments"][0],
        json!({"name": "environment", "description": "Environment name", "required": true})
    );

    let got = request(
        &conn,
        &mut rx,
        6,
        "prompts/get",
        json!({
            "name": prompt_name,
            "arguments": {"environment": "Staging", "focus": "taxes"}
        }),
    )
    .await;
    assert_eq!(got["result"]["description"], "Review a sale.order");
    assert_eq!(got["result"]["messages"][0]["role"], "user");
    assert_eq!(
        got["result"]["messages"][0]["content"],
        json!({"type": "text", "text": "Review sale.order in Staging (taxes)."})
    );
    let missing = request(
        &conn,
        &mut rx,
        7,
        "prompts/get",
        json!({"name": prompt_name, "arguments": {}}),
    )
    .await;
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    let unknown = request(
        &conn,
        &mut rx,
        8,
        "prompts/get",
        json!({"name": "plugin.none.x"}),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");

    // A 2025-06-18 session keeps that revision's own code for a missing resource, and none of the new fields.
    let (tx, mut replies) = mpsc::channel(64);
    let legacy = McpConnection::new(core.clone(), client_a.clone(), tx);
    let mut ask = async |id: u64, method: &str, params: Value| {
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        legacy.on_message(message.to_string().as_bytes()).await;
        tokio::time::timeout(Duration::from_secs(5), replies.recv())
            .await
            .expect("reply within deadline")
            .expect("channel open")
    };
    ask(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "old", "version": "1"}}),
    )
    .await;
    let listed = ask(2, "resources/list", json!({})).await;
    assert!(listed["result"]["ttlMs"].is_null(), "{listed}");
    let denied = ask(3, "resources/read", json!({"uri": b_only_uri})).await;
    assert_eq!(denied["error"]["code"], -32002);
    let missing = ask(4, "prompts/get", json!({"name": prompt_name})).await;
    assert_eq!(missing["error"]["code"], -32602, "{missing}");

    // Disabling the plugin hides its resources and prompts immediately.
    core.set_plugin_enabled(&plugin.id, false).await.unwrap();
    assert!(core.mcp_resources(&client_a).await.unwrap().is_empty());
    assert!(core.mcp_prompts(&client_a).await.unwrap().is_empty());
    assert!(
        core.mcp_read_resource(&client_a, &disabled_uri)
            .await
            .is_err()
    );
    let listed = request(&conn, &mut rx, 8, "resources/list", json!({})).await;
    assert_eq!(listed["result"]["resources"], json!([]));
    let prompts = request(&conn, &mut rx, 9, "prompts/list", json!({})).await;
    assert_eq!(prompts["result"]["prompts"], json!([]));

    // Changing resources or prompts turns the plugin off and resets code_updates.
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    let mut changed = draft;
    changed.id = Some(plugin.id.clone());
    changed.resources.pop();
    let updated = core.save_plugin(changed).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);
    assert_eq!(updated.resources.len(), 1);
}

#[tokio::test]
async fn fields_and_models_surface_plugin_context_hints_for_covered_models() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    let client = client_for(&core, "agent", ClientScope::Only(vec![env.id.clone()])).await;

    // Save through the MCP tool so the schema accepts resources and prompts too.
    let saved = core
        .run_tool(
            &client,
            "plugin_save",
            json!({
                "name": "Example Model Docs",
                "html": "<p>Model docs</p>",
                "permissions": ["mcp_context"],
                "resources": [
                    {
                        "slug": "models/res-partner",
                        "name": "Contact guide",
                        "description": "Fields and relations of res.partner",
                        "mime_type": "text/markdown",
                        "model": "res.partner",
                        "environments": ["A"],
                        "content": "# res.partner"
                    }
                ],
                "prompts": [
                    {
                        "name": "check_orders",
                        "description": "Check sale.order records",
                        "model": "sale.order",
                        "arguments": [{ "name": "limit", "description": "How many", "required": true }],
                        "template": "Show up to {{limit}} sale.order records."
                    }
                ]
            }),
        )
        .await
        .unwrap();
    let plugin_id = saved.data["id"].as_str().unwrap().to_string();
    let uri = format!("odx://plugin/{plugin_id}/models/res-partner");

    // Saved turned off: no hints yet.
    let fields = core
        .run_tool(
            &client,
            "fields",
            json!({"env": "A", "model": "res.partner"}),
        )
        .await
        .unwrap();
    assert!(fields.meta.get("plugin_context").is_none());

    core.set_plugin_enabled(&plugin_id, true).await.unwrap();

    let fields = core
        .run_tool(
            &client,
            "fields",
            json!({"env": "A", "model": "res.partner"}),
        )
        .await
        .unwrap();
    assert_eq!(
        fields.meta["plugin_context"],
        json!([{
            "uri": uri,
            "name": "Contact guide",
            "description": "Fields and relations of res.partner",
            "plugin": "Example Model Docs",
        }])
    );
    let other = core
        .run_tool(&client, "fields", json!({"env": "A", "model": "res.users"}))
        .await
        .unwrap();
    assert!(other.meta.get("plugin_context").is_none());

    let models = core
        .run_tool(&client, "models", json!({"env": "A", "q": "res"}))
        .await
        .unwrap();
    assert_eq!(
        models.meta["plugin_context_models"],
        json!({"res.partner": [{
            "uri": uri,
            "name": "Contact guide",
            "description": "Fields and relations of res.partner",
            "plugin": "Example Model Docs",
        }]})
    );
    assert!(
        models.meta["plugin_context_models"]
            .get("sale.order")
            .is_none(),
        "a prompt model does not create a resource hint"
    );
    // Only the models of this page carry their hints.
    let others = core
        .run_tool(&client, "models", json!({"env": "A", "q": "sale"}))
        .await
        .unwrap();
    assert!(others.meta.get("plugin_context_models").is_none());

    // Turning it off removes the hints immediately.
    core.set_plugin_enabled(&plugin_id, false).await.unwrap();
    let fields = core
        .run_tool(
            &client,
            "fields",
            json!({"env": "A", "model": "res.partner"}),
        )
        .await
        .unwrap();
    assert!(fields.meta.get("plugin_context").is_none());
    let models = core
        .run_tool(&client, "models", json!({"env": "A", "q": "res"}))
        .await
        .unwrap();
    assert!(models.meta.get("plugin_context_models").is_none());
}

#[tokio::test]
async fn plugins_tool_filters_mcp_resources_and_prompts_by_client_environments() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let env_a = core
        .save_environment(support::draft("EnvA", "https://a.example.test"))
        .await
        .unwrap();
    let env_b = core
        .save_environment(support::draft("EnvB", "https://b.example.test"))
        .await
        .unwrap();

    let draft: odx_core::PluginDraft = serde_json::from_value(json!({
        "name": "Scoped Context",
        "permissions": ["mcp_context"],
        "resources": [
            {
                "slug": "for-a",
                "name": "A guide",
                "environments": ["EnvA"],
                "content": "Visible in A"
            },
            {
                "slug": "for-b",
                "name": "B secret guide",
                "environments": ["EnvB"],
                "content": "ONLY_FOR_ENV_B_CONTENT"
            }
        ],
        "prompts": [
            {
                "name": "prompt_a",
                "environments": ["EnvA"],
                "template": "Prompt for A"
            },
            {
                "name": "prompt_b",
                "environments": ["EnvB"],
                "template": "ONLY_FOR_ENV_B_PROMPT"
            }
        ]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    // A plugin scoped exclusively to EnvB must expose zero resources/prompts to client_a.
    let b_only_draft: odx_core::PluginDraft = serde_json::from_value(json!({
        "name": "EnvB Only Context",
        "permissions": ["mcp_context"],
        "environments": ["EnvB"],
        "resources": [{
            "slug": "b-private",
            "name": "B private",
            "content": "B_ONLY_PLUGIN_RESOURCE"
        }]
    }))
    .unwrap();
    let b_only = core.save_plugin(b_only_draft).await.unwrap();
    core.set_plugin_enabled(&b_only.id, true).await.unwrap();

    let client_a = client_for(&core, "agent-a", ClientScope::Only(vec![env_a.id.clone()])).await;

    // 1. `plugins()` list never discloses EnvB resources or prompts.
    let list = core
        .run_tool(&client_a, "plugins", json!({}))
        .await
        .unwrap();
    let list_text = serde_json::to_string(&list.data).unwrap();
    assert!(list_text.contains("for-a"));
    assert!(list_text.contains("prompt_a"));
    assert!(!list_text.contains("for-b"));
    assert!(!list_text.contains("ONLY_FOR_ENV_B_CONTENT"));
    assert!(!list_text.contains("prompt_b"));
    assert!(!list_text.contains("ONLY_FOR_ENV_B_PROMPT"));
    assert!(!list_text.contains("B_ONLY_PLUGIN_RESOURCE"));

    // 2. `plugins(id=...)` also strips EnvB resources and prompts.
    let detail = core
        .run_tool(&client_a, "plugins", json!({"id": plugin.id}))
        .await
        .unwrap();
    let detail_text = serde_json::to_string(&detail.data).unwrap();
    assert!(detail_text.contains("for-a"));
    assert!(!detail_text.contains("ONLY_FOR_ENV_B_CONTENT"));
    assert!(!detail_text.contains("ONLY_FOR_ENV_B_PROMPT"));

    let b_detail = core
        .run_tool(&client_a, "plugins", json!({"id": b_only.id}))
        .await
        .unwrap();
    assert!(b_detail.data.get("resources").is_none());
    assert!(
        !serde_json::to_string(&b_detail.data)
            .unwrap()
            .contains("B_ONLY_PLUGIN_RESOURCE")
    );
    let _ = env_b;
}
