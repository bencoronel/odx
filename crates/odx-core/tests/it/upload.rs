//! Files agents send to Odoo, from the folders the user authorized.
use crate::flow;
use crate::four_envs::{Fixture, fixture};
use odx_core::WriteMode;
use serde_json::{Value, json};
use std::path::PathBuf;

async fn with_file() -> (Fixture, PathBuf) {
    let f = fixture().await;
    let folder = std::fs::canonicalize(f.tmp.path())
        .unwrap()
        .join("invoices");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("invoice.pdf");
    std::fs::write(&file, "%PDF fixture").unwrap();
    f.core
        .save_upload_folders(vec![folder.to_string_lossy().into_owned()])
        .await
        .unwrap();
    f.core
        .set_write_mode(&f.id("sim-a"), WriteMode::Approval, None)
        .await
        .unwrap();
    (f, file)
}
fn attach(file: &std::path::Path) -> Value {
    json!({"env":"sim-a","path":file,"model":"res.partner","id":3,"format":"json"})
}
/// Values of the last `method` Odoo received.
fn sent(f: &Fixture, method: &str) -> Value {
    let calls = f.sim.counts.calls();
    calls.iter().rev().find(|call| call[4] == method).unwrap()[5].clone()
}
/// base64 of "%PDF fixture".
const CONTENT: &str = "JVBERiBmaXh0dXJl";

#[tokio::test]
async fn an_approval_shows_the_file_and_sends_its_content() {
    let (f, file) = with_file().await;
    let (call, pending) = flow::queue(&f.core, &f.client, "upload", attach(&file)).await;
    assert_eq!(
        (pending.model.as_str(), pending.method.as_str()),
        ("ir.attachment", "create")
    );
    let shown = &pending.args[0];
    assert_eq!(
        (&shown["name"], &shown["res_id"]),
        (&json!("invoice.pdf"), &json!(3))
    );
    assert_eq!(
        (&shown["datas"]["file"], &shown["datas"]["bytes"]),
        (&json!(file), &json!(12))
    );
    // The file is not a value to correct.
    let swap = serde_json::from_value(json!([{"datas": "b3RoZXI="}])).unwrap();
    assert!(f.core.approve_corrected(&pending.id, &swap).await.is_err());

    f.core.decide(&pending.id, true).await.unwrap();
    let out = call.await.unwrap().unwrap();
    assert_eq!(
        out.data,
        json!({"model":"ir.attachment","id":7,"field":"datas","bytes":12})
    );
    assert_eq!(
        sent(&f, "create"),
        json!([{"name":"invoice.pdf","res_model":"res.partner","res_id":3,"datas":CONTENT}])
    );
    let details = f.core.activity_details(pending.id).await.unwrap().unwrap();
    let request = details.request.unwrap().text;
    assert!(
        request.contains("invoice.pdf") && !request.contains(CONTENT),
        "{request}"
    );
}

#[tokio::test]
async fn a_changed_file_or_a_withdrawn_folder_is_never_sent() {
    let (f, file) = with_file().await;
    for withdraw in [false, true] {
        let (call, pending) = flow::queue(&f.core, &f.client, "upload", attach(&file)).await;
        if withdraw {
            f.core.save_upload_folders(vec![]).await.unwrap();
        } else {
            std::fs::write(&file, "%PDF another").unwrap();
        }
        let error = f.core.decide(&pending.id, true).await.unwrap_err();
        let code = if withdraw { "no_folders" } else { "changed" };
        assert_eq!(error.code(), format!("validation.upload.{code}"));
        assert_eq!(flow::error_code(call).await, "invalid_arguments");
    }
    assert_eq!(f.sim.counts.writes(), 0);
    // With no folder nothing is even queued.
    let error = f.run("upload", attach(&file)).await.unwrap_err();
    assert!(
        error.message.contains("has not authorized any folder"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn a_binary_field_is_written_under_the_write_mode() {
    let (f, file) = with_file().await;
    let into = |field: &str| {
        let mut args = attach(&file);
        (args["model"], args["id"], args["field"]) =
            (json!("ir.attachment"), json!(9), json!(field));
        args
    };
    let error = f.run("upload", into("name")).await.unwrap_err();
    assert!(
        error.message.contains("not a binary field"),
        "{}",
        error.message
    );
    f.core
        .set_write_mode(&f.id("sim-a"), WriteMode::Permanent, None)
        .await
        .unwrap();
    let out = f.run("upload", into("datas")).await.unwrap();
    assert_eq!(out.data["id"], 9);
    assert_eq!(sent(&f, "write"), json!([[9], {"datas": CONTENT}]));

    f.core
        .set_write_mode(&f.id("sim-a"), WriteMode::ReadOnly, None)
        .await
        .unwrap();
    assert_eq!(
        f.run("upload", into("datas")).await.unwrap_err().code,
        "forbidden"
    );
}

#[tokio::test]
async fn new_upload_folders_must_exist_and_saved_ones_may_be_unmounted() {
    let (f, file) = with_file().await;
    let folder = file.parent().unwrap().to_string_lossy().into_owned();
    for bad in ["/", "relative", "/no/such/folder"] {
        let error = f
            .core
            .save_upload_folders(vec![bad.into()])
            .await
            .unwrap_err();
        assert_eq!(error.code(), "validation.upload.folder_invalid");
    }
    std::fs::remove_dir_all(&folder).unwrap();
    let saved = f
        .core
        .save_upload_folders(vec![folder.clone(), folder.clone()])
        .await
        .unwrap();
    assert_eq!(saved, [folder]);
}
