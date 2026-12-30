//! Test bridge for the desktop rule form and for shared files (themes, plugins, team bundles). Uses the same vault and save path as the app.
use odx_core::{Core, RuleDraft};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;

#[path = "../tests/it/flow/mod.rs"]
mod flow;
#[path = "../tests/support/mod.rs"]
mod support;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("missing vault path")?;
    let core = Arc::new(Core::new(path)?);
    if core.status().await == "absent" {
        core.create("desktop rule contract test password").await?;
    } else {
        core.unlock("desktop rule contract test password").await?;
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let command: Value = serde_json::from_str(&input)?;
    let result = match command["op"].as_str() {
        Some("save") => {
            let draft: RuleDraft = serde_json::from_value(command["draft"].clone())?;
            serde_json::to_value(core.save_rule(draft).await?)?
        }
        Some("call") => {
            call(
                &core,
                command["name"].as_str().unwrap_or(""),
                &command["arg"],
            )
            .await?
        }
        Some("list") => serde_json::to_value(core.rules(None).await?)?,
        Some("verify") => {
            let sim = support::simulator().await;
            core.save_environment(support::draft("Rule contract simulator", &sim.url))
                .await?;
            let client = flow::client(&core).await;
            let result = core
                .run_tool(
                    &client,
                    "search_read",
                    json!({
                        "env":"Rule contract simulator", "model":"res.partner",
                        "fields":["id", "name", "api_token", "password"]
                    }),
                )
                .await
                .map_err(|error| format!("{error:?}"))?;
            let sent = sim
                .counts
                .calls()
                .into_iter()
                .find(|call| call[4] == "search_read")
                .ok_or("missing simulated call")?;
            json!({"data":result.data, "fields":sent[6]["fields"]})
        }
        _ => return Err("invalid operation".into()),
    };
    use std::io::Write;
    writeln!(std::io::stdout().lock(), "{}", json!(result))?;
    Ok(())
}

/// One desktop command by its core name: what exporting and importing shared files use.
async fn call(core: &Core, name: &str, arg: &Value) -> Result<Value, Box<dyn std::error::Error>> {
    fn draft<T: serde::de::DeserializeOwned>(arg: &Value) -> serde_json::Result<T> {
        serde_json::from_value(arg.clone())
    }
    let text = |key: &str| arg[key].as_str().unwrap_or_default().to_owned();
    Ok(match name {
        "environments" => serde_json::to_value(core.environments().await?)?,
        "save_environment" => serde_json::to_value(core.save_environment(draft(arg)?).await?)?,
        "themes" => serde_json::to_value(core.themes().await?)?,
        "save_theme" => serde_json::to_value(core.save_theme(draft(arg)?).await?)?,
        "plugins" => serde_json::to_value(core.plugins().await?)?,
        "save_plugin" => serde_json::to_value(core.save_plugin(draft(arg)?).await?)?,
        "enable_plugin" => serde_json::to_value(core.set_plugin_enabled(&text("id"), true).await?)?,
        "enable_rule_pack" => serde_json::to_value(
            core.set_rule_pack_enabled(&text("plugin"), &text("pack"), None, true)
                .await?,
        )?,
        "dashboards" => serde_json::to_value(core.dashboards().await?)?,
        "save_dashboard" => serde_json::to_value(core.save_dashboard(draft(arg)?).await?)?,
        "views" => serde_json::to_value(core.views().await?)?,
        _ => return Err(format!("unknown call {name}").into()),
    })
}
