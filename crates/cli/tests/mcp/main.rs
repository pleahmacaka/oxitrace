use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::TokioChildProcess;
use serde_json::{Value, json};

const OXT: &str = env!("CARGO_BIN_EXE_oxt");

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/freerouting/fixtures")
        .join(name)
}

fn oxt(args: &[&str]) {
    let status = Command::new(OXT).args(args).status().expect("oxt runs");
    assert!(status.success(), "oxt {args:?} failed");
}

struct Daemon(String);

impl Daemon {
    fn start() -> Daemon {
        let name = format!("oxt-mcp-test-{}", std::process::id());
        oxt(&["daemon", "start", "--no-analytics", "--endpoint", &name]);

        Daemon(name)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = Command::new(OXT)
            .args(["daemon", "stop", "--endpoint", &self.0])
            .status();
    }
}

type Mcp = RunningService<RoleClient, ()>;

async fn call(client: &Mcp, tool: &'static str, arguments: Value) -> CallToolResult {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    let result = client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .expect("tool call answers");
    assert_ne!(result.is_error, Some(true), "{tool} failed: {result:?}");

    result
}

fn text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().expect("text content").text
}

async fn json(client: &Mcp, tool: &'static str, arguments: Value) -> Value {
    serde_json::from_str(text(&call(client, tool, arguments).await)).expect("json content")
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_routes_a_board_through_mcp_only() {
    let daemon = Daemon::start();
    let board = fixture("routing-without-vias.dsn");
    let mut command = tokio::process::Command::new(OXT);
    command.args(["mcp", "--endpoint", &daemon.0]);
    let client =
        ().serve(TokioChildProcess::new(command).expect("mcp starts"))
            .await
            .expect("mcp initializes");

    let tools: Vec<String> = client
        .list_all_tools()
        .await
        .expect("tools list")
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    assert!(tools.contains(&"autoroute_start".to_string()), "{tools:?}");

    let loaded = json(
        &client,
        "board_load",
        json!({ "path": board.display().to_string(), "deterministic": true }),
    )
    .await;
    assert!(loaded["session"].as_u64().is_some());

    let summary = json(&client, "board_summary", json!({})).await;
    assert!(summary["metrics"]["unrouted"].as_i64().expect("unrouted") > 0);
    assert!(!summary["layers"].as_array().expect("layers").is_empty());

    let job = json(&client, "autoroute_start", json!({ "deterministic": true })).await["job"]
        .as_u64()
        .expect("job id");
    let deadline = Instant::now() + Duration::from_secs(120);

    loop {
        let status = json(&client, "job_status", json!({ "job": job })).await;

        match status["state"].as_str() {
            Some("completed") => break,
            Some("queued" | "running") => {}
            other => panic!("job ended {other:?}: {status}"),
        }

        assert!(Instant::now() < deadline, "autoroute did not finish");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let metrics = json(&client, "metrics", json!({})).await;
    assert_eq!(metrics["unrouted"], 0, "{metrics}");
    assert_eq!(metrics["completion"], 1.0);

    let drc = json(&client, "drc_run", json!({})).await;
    assert_eq!(drc["total"], 0, "{drc}");

    let exported = call(&client, "export", json!({})).await;
    let one_shot = std::env::temp_dir().join(format!("oxt-mcp-test-{}.ses", std::process::id()));
    oxt(&[
        "-de",
        &board.display().to_string(),
        "-do",
        &one_shot.display().to_string(),
        "--deterministic",
    ]);
    let expected = std::fs::read_to_string(&one_shot).expect("one-shot ses");
    let _ = std::fs::remove_file(&one_shot);
    assert_eq!(text(&exported), expected);

    let preview = call(
        &client,
        "render_preview",
        json!({ "width": 320, "height": 240 }),
    )
    .await;
    let image = preview.content[0].as_image().expect("image content");
    assert_eq!(image.mime_type, "image/png");
    let png = STANDARD.decode(&image.data).expect("base64 image");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

    let undone = json(&client, "undo", json!({})).await;
    assert!(
        undone["unrouted"].as_i64().expect("unrouted") > 0,
        "{undone}"
    );

    let kicad = client
        .call_tool(
            CallToolRequestParams::new("export").with_arguments(
                json!({ "format": "kicad" })
                    .as_object()
                    .cloned()
                    .expect("object"),
            ),
        )
        .await
        .expect("tool call answers");
    assert_ne!(kicad.is_error, Some(true));
    let exported = kicad.content[0].as_text().expect("text").text.clone();
    let exported: serde_json::Value = serde_json::from_str(&exported).expect("KiCad JSON");
    assert!(exported["traces"].is_array(), "{exported}");

    client.cancel().await.expect("mcp stops");
}
