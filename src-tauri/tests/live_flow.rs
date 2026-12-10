//! Manual live check against a running Hermes Yggdrasil host.
//!
//! ```bash
//! HERMES_YGG_TEST_PORT=45999 HERMES_YGG_TEST_KEY="$(cat ygg.key)" \
//!   cargo test --test live_flow -- --ignored --nocapture
//! ```
//!
//! The local `yggstack` must already map the port to the host, for example:
//! `yggstack -useconffile ygg.conf -local-tcp 127.0.0.1:45999:[host]:4242`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hermes_ygg_app_lib::client::{
    delete_session, download_file, run_exchange_full, ui_response_channel, ExchangeTimeouts,
    PendingAttachment, SessionDeleteResult, UiResponse,
};
use hermes_ygg_app_lib::identity::Identity;
use hermes_ygg_app_lib::protocol::{FileRef, ServerFrame};

const ATTACHMENT_WORD: &str = "platypus";

fn identity() -> Identity {
    let value = std::env::var("HERMES_YGG_TEST_KEY").expect("HERMES_YGG_TEST_KEY");
    let key = if value.contains('/') && std::path::Path::new(&value).is_file() {
        std::fs::read_to_string(&value).expect("read key file")
    } else {
        value
    };
    Identity::from_key_hex(key.trim()).expect("identity")
}

fn port() -> u16 {
    std::env::var("HERMES_YGG_TEST_PORT")
        .expect("HERMES_YGG_TEST_PORT")
        .parse()
        .expect("port")
}

fn session_id(label: &str) -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    format!("live-{label}-{seconds}")
}

fn timeouts() -> ExchangeTimeouts {
    ExchangeTimeouts {
        handshake: Duration::from_secs(30),
        turn: Duration::from_secs(240),
    }
}

fn text_of(frames: &[ServerFrame]) -> String {
    frames
        .iter()
        .filter_map(|frame| match frame {
            ServerFrame::Delta { content } => Some(content.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires HERMES_YGG_TEST_PORT and HERMES_YGG_TEST_KEY"]
async fn live_prompt_user_attachment_file_and_delete() {
    let identity = identity();
    let port = port();

    // 1. A UI tool round trip on the same turn.
    let session = session_id("ui");
    let (control, control_rx) = ui_response_channel();
    let control_for_frames = control.clone();
    let mut frames = Vec::new();
    run_exchange_full(
        port,
        &identity,
        &session,
        "Call the ygg_prompt_user tool to ask me whether I approve, with Yes and No buttons. \
         Wait for my answer in this same turn. After the tool result, reply with exactly the \
         answer I chose.",
        timeouts(),
        &[],
        |frame| {
            if let ServerFrame::ToolWait(control) = &frame {
                let _ = control_for_frames.send(UiResponse {
                    request_id: control.request_id.clone(),
                    tool_call_id: control.tool_call_id.clone(),
                    response_type: "answer".to_owned(),
                    payload: serde_json::json!({ "value": "Yes" }),
                });
            }
            frames.push(frame);
        },
        Some(control_rx),
    )
    .await
    .expect("prompt_user turn");
    drop(control);

    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::Tool(call) if call.name == "prompt_user")));
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::ToolWait(_))));
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::ToolResult(_))));
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));
    assert!(text_of(&frames).contains("Yes"));
    eprintln!("prompt_user frames: {}", frames.len());

    // 2. An uploaded attachment reaches the agent.
    let session = session_id("attachment");
    let attachment = PendingAttachment {
        id: "live-attachment".to_owned(),
        name: "notes.txt".to_owned(),
        mime: "text/plain".to_owned(),
        size: format!("secret word: {ATTACHMENT_WORD}\n").len() as u64,
        data: format!("secret word: {ATTACHMENT_WORD}\n").into_bytes(),
    };
    let mut frames = Vec::new();
    run_exchange_full(
        port,
        &identity,
        &session,
        "The attached file notes.txt contains a secret word. Read it and reply with exactly \
         that word.",
        timeouts(),
        &[attachment],
        |frame| frames.push(frame),
        None,
    )
    .await
    .expect("attachment turn");
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));
    assert!(text_of(&frames).contains(ATTACHMENT_WORD));
    eprintln!("attachment frames: {}", frames.len());

    // 3. A served file is offered and downloads with a matching hash.
    let session = session_id("file");
    let mut frames = Vec::new();
    let mut offer: Option<FileRef> = None;
    run_exchange_full(
        port,
        &identity,
        &session,
        "Use the ygg_serve_files tool to offer the file live-check.txt from the served \
         directory. Do not read the file. After the tool returns, reply with exactly: offered.",
        timeouts(),
        &[],
        |frame| {
            if let ServerFrame::FileRef(file) = &frame {
                offer = Some(file.clone());
            }
            frames.push(frame);
        },
        None,
    )
    .await
    .expect("file turn");
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));
    let offer = offer.expect("file offer");
    assert_eq!(offer.name, "live-check.txt");
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("live-check.txt");
    let downloaded = download_file(port, &identity, &offer, &destination, None)
        .await
        .expect("download");
    assert_eq!(downloaded, offer.size);
    let bytes = std::fs::read(&destination).expect("downloaded file");
    assert_eq!(bytes, b"live file payload 12345\n");
    eprintln!("file offer: {} bytes", downloaded);

    // 4. Deleting the session removes the agent-side session too.
    assert_eq!(
        delete_session(port, &identity, &session)
            .await
            .expect("delete"),
        SessionDeleteResult::Deleted
    );
    eprintln!("deleted {session}");
}
