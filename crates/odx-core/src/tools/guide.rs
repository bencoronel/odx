//! Authoring guides: the long formats the save tools would otherwise repeat in every tools/list.
use crate::{
    ErrorCode,
    output::{ToolError, ToolOutput},
    tools::args::Args,
};
use serde_json::{Value, json};

pub(crate) fn tool_guide(arguments: Value) -> Result<ToolOutput, ToolError> {
    let mut args = Args::for_tool("guide", arguments)?;
    let text = match args.str("topic")?.as_str() {
        "plugin" => include_str!("guides/plugin.md"),
        "dashboard" => include_str!("guides/dashboard.md"),
        "theme" => include_str!("guides/theme.md"),
        _ => {
            return Err(ToolError::invalid(
                "topic must be plugin, dashboard or theme",
            ));
        }
    };
    Ok(ToolOutput::compact(json!(text)))
}

/// Point an agent that skipped the guide to it when a save tool refuses its arguments.
pub(crate) fn hint(tool: &str, mut error: ToolError) -> ToolError {
    let topic = match tool {
        "plugin_save" => "plugin",
        "dashboard_save" | "dashboard_patch_widget" => "dashboard",
        "theme_save" => "theme",
        _ => return error,
    };
    if error.code == ErrorCode::InvalidArguments {
        error
            .message
            .push_str(&format!("; see guide(\"{topic}\") for the format"));
    }
    error
}
