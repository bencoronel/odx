//! The upload tool: a local file becomes an attachment or a binary field, as a write like any other. Only files in
//! folders the user authorized (see `approval::Upload`).
use super::{
    args::{Args, common, model, record_id},
    write::Mutation,
};
use crate::{
    approval::{Handling, Submitted, Upload},
    clients::{Capability, ClientIdentity},
    execution::{Core, Upstream},
    odoo::vocabulary::is_identifier,
    output::{ToolError, ToolOutput},
    policed::{CallSpec, kw},
    policy::Effect,
};
use serde_json::{Map, Value, json};
use std::{path::PathBuf, sync::Arc};

impl Core {
    pub(super) async fn tool_upload(
        self: &Arc<Self>,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("upload", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let wait_approval = !args.has("wait_approval") || args.bool("wait_approval")?;
        let env_name = args.str("env")?;
        let path = PathBuf::from(args.str("path")?);
        let call_context = args.object("context")?;
        let model = model(&mut args)?;
        let id = record_id(&mut args)?;
        let field = args.str_opt("field")?;
        let name = args.str_opt("name")?;
        if field.is_some() && name.is_some() {
            return Err(ToolError::invalid(
                "name is the attachment's name; a binary field has none",
            ));
        }
        let target = self
            .target(client, &env_name, Capability::OdooWriteRequest)
            .await?;
        let mut up = Upstream::start();
        if let Some(field) = &field {
            if !is_identifier(field, false) {
                return Err(ToolError::invalid(format!("invalid field: {field}")));
            }
            let described = self
                .read_call(
                    CallSpec::read(
                        client,
                        &target,
                        &model,
                        "fields_get",
                        json!([]),
                        kw(&[
                            ("allfields", json!([field])),
                            ("attributes", json!(["type"])),
                        ]),
                        &Value::Object(call_context.clone()),
                    ),
                    &mut up,
                )
                .await?;
            if described[field]["type"] != "binary" {
                return Err(ToolError::invalid(format!(
                    "{model}.{field} is not a binary field"
                )));
            }
        }
        let file = {
            let _permit = self.limits.download_permit().await?;
            let mut file = self.upload_file(path).await?;
            let bytes = file.content.len();
            file.content = Vec::new();
            json!({"file": file.path.to_string_lossy(), "bytes": bytes, "sha256": file.sha256})
        };
        let upload = Upload {
            path: PathBuf::from(file["file"].as_str().unwrap_or_default()),
            sha256: file["sha256"].as_str().unwrap_or_default().to_owned(),
            field: field.clone().unwrap_or_else(|| "datas".into()),
        };
        let (written, method, positional) = match &field {
            Some(field) => (
                json!({"model": model, "id": id, "field": field}),
                "write",
                vec![json!([id]), json!({field: file})],
            ),
            None => {
                let name = name.unwrap_or_else(|| {
                    let name = upload.path.file_name().unwrap_or_default();
                    name.to_string_lossy().into_owned()
                });
                (
                    json!({"model": "ir.attachment", "field": "datas"}),
                    "create",
                    vec![json!({"name": name, "res_model": model, "res_id": id, "datas": file})],
                )
            }
        };
        let call = Mutation {
            model: written["model"].as_str().unwrap_or_default().to_owned(),
            method: method.into(),
            positional,
            kwargs: Map::new(),
            call_context,
        };
        let handling = Handling {
            detach: !wait_approval,
            upload: Some(upload),
            ..Handling::default()
        };
        let submitted = self
            .submit_mutation(client, &target, call, Effect::Write, handling)
            .await?;
        let mut meta = Map::new();
        let data = match submitted {
            Submitted::Pending { id, expires_at } => {
                json!({"approval_id": id, "status": "pending", "expires_at": expires_at})
            }
            Submitted::Done(result, sent, wait, corrected) => {
                up.absorb(&sent);
                meta.insert("approval_wait_ms".into(), json!(wait.as_millis() as u64));
                if let Some(values) = corrected {
                    meta.insert(crate::approval::CORRECTED.into(), values);
                }
                let mut written = written;
                if method == "create" {
                    // Odoo answers a created id alone or in a list, by protocol.
                    written["id"] = result.get(0).cloned().unwrap_or(result);
                }
                written["bytes"] = file["bytes"].clone();
                written
            }
        };
        up.write_meta(&mut meta);
        Ok(ToolOutput {
            data,
            meta,
            format,
            trunc,
        })
    }
}
