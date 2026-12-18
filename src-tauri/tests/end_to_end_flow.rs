//! End-to-end fake-server flow: prompt with an attachment, a UI tool round
//! trip, a file offer and download, rename, and deletion. The client and the
//! session store are the production code; only the server is fake.

use std::time::Duration;

use base64::Engine;
use hermes_ygg_app_lib::client::{
    delete_session, download_file, run_exchange_full, ui_response_channel, ExchangeTimeouts,
    PendingAttachment, SessionDeleteResult, UiResponse,
};
use hermes_ygg_app_lib::identity::Identity;
use hermes_ygg_app_lib::protocol::{FileRef, ServerFrame};
use hermes_ygg_app_lib::sessions::{MessageStatus, SessionStore, StoredAttachment, StoredFileRef};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};

const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
const NONCE: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const ATTACHMENT_ID: &str = "attachment-1";
const ATTACHMENT_BYTES: &[u8] = b"hello attachment";
const FILE_ID: &str = "file-1";
const FILE_BYTES: &[u8] = b"served report";

fn identity() -> Identity {
    Identity::from_key_hex(ZERO_KEY).expect("identity")
}

async fn handshake(stream: TcpStream) -> (BufReader<OwnedReadHalf>, OwnedWriteHalf) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(
            format!("{{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"{NONCE}\"}}\n").as_bytes(),
        )
        .await
        .expect("challenge");
    let mut hello = String::new();
    reader.read_line(&mut hello).await.expect("hello");
    let value: serde_json::Value = serde_json::from_str(hello.trim()).expect("hello json");
    assert_eq!(value["type"], "hello");
    assert_eq!(value["nonce"], NONCE);
    assert!(hermes_ygg_app_lib::identity::verify_signature(
        value["pubkey"].as_str().expect("pubkey"),
        NONCE,
        value["sig"].as_str().expect("sig"),
    ));
    write
        .write_all(
            b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"attachments\",\"generative-ui\",\"ui-control\",\"session-delete\",\"file-transfer\"]}\n",
        )
        .await
        .expect("server hello");
    (reader, write)
}

async fn next_json(reader: &mut BufReader<OwnedReadHalf>) -> serde_json::Value {
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("line");
    serde_json::from_str(line.trim()).expect("json line")
}

async fn serve_prompt(stream: TcpStream, session_id: &str) {
    let (mut reader, mut write) = handshake(stream).await;
    let prompt = next_json(&mut reader).await;
    assert_eq!(prompt["type"], "prompt");
    assert_eq!(prompt["session_id"], session_id);
    assert_eq!(prompt["text"], "summarize the note");
    let attachments = prompt["attachments"].as_array().expect("attachments");
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0]["id"], ATTACHMENT_ID);
    assert_eq!(attachments[0]["name"], "notes.txt");
    assert_eq!(attachments[0]["size"], ATTACHMENT_BYTES.len());

    let mut received = Vec::new();
    while received.len() < ATTACHMENT_BYTES.len() {
        let chunk = next_json(&mut reader).await;
        assert_eq!(chunk["type"], "attachment");
        assert_eq!(chunk["id"], ATTACHMENT_ID);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(chunk["data"].as_str().expect("data"))
            .expect("base64");
        received.extend_from_slice(&bytes);
    }
    assert_eq!(received, ATTACHMENT_BYTES);

    write
        .write_all(
            format!(
                "{{\"type\":\"start\",\"session_id\":\"{session_id}\"}}\n\
                 {{\"type\":\"tool\",\"id\":\"call-1\",\"name\":\"prompt_user\",\"arguments\":{{\"question\":\"Include the appendix?\",\"choices\":[\"Yes\",\"No\"]}},\"truncated\":false,\"mode\":\"prompt_user\"}}\n\
                 {{\"type\":\"tool_wait\",\"request_id\":\"ui-1\",\"tool_call_id\":\"call-1\",\"mode\":\"prompt_user\"}}\n"
            )
            .as_bytes(),
        )
        .await
        .expect("tool frames");

    let answer = next_json(&mut reader).await;
    assert_eq!(answer["type"], "ui_response");
    assert_eq!(answer["request_id"], "ui-1");
    assert_eq!(answer["tool_call_id"], "call-1");
    assert_eq!(answer["response_type"], "answer");
    assert_eq!(answer["payload"]["value"], "No");

    write
        .write_all(
            format!(
                "{{\"type\":\"tool_result\",\"request_id\":\"ui-1\",\"tool_call_id\":\"call-1\",\"mode\":\"prompt_user\"}}\n\
                 {{\"type\":\"delta\",\"content\":\"Here is the report.\"}}\n\
                 {{\"type\":\"file_ref\",\"id\":\"{FILE_ID}\",\"name\":\"report.txt\",\"mime\":\"text/plain\",\"size\":{},\"sha256\":\"{}\"}}\n\
                 {{\"type\":\"done\",\"metadata\":{{\"schema\":1,\"generated_at\":\"2026-01-01T00:00:00Z\",\"latency_ms\":12,\"model\":\"hermes-test\"}}}}\n",
                FILE_BYTES.len(),
                sha256_hex(FILE_BYTES),
            )
            .as_bytes(),
        )
        .await
        .expect("terminal frames");
    let _ = write.shutdown().await;
}

async fn serve_download(stream: TcpStream) {
    let (mut reader, mut write) = handshake(stream).await;
    let request = next_json(&mut reader).await;
    assert_eq!(request["type"], "file_get");
    assert_eq!(request["file_id"], FILE_ID);
    assert_eq!(request["offset"], 0);
    let encoded = base64::engine::general_purpose::STANDARD.encode(FILE_BYTES);
    write
        .write_all(
            format!(
                "{{\"type\":\"file_data\",\"file_id\":\"{FILE_ID}\",\"offset\":0,\"data\":\"{encoded}\",\"eof\":true}}\n"
            )
            .as_bytes(),
        )
        .await
        .expect("file chunk");
    let _ = write.shutdown().await;
}

async fn serve_delete(stream: TcpStream, session_id: &str) {
    let (mut reader, mut write) = handshake(stream).await;
    let request = next_json(&mut reader).await;
    assert_eq!(request["type"], "delete_session");
    assert_eq!(request["session_id"], session_id);
    write
        .write_all(
            format!(
                "{{\"type\":\"delete_session\",\"session_id\":\"{session_id}\",\"deleted\":true}}\n"
            )
            .as_bytes(),
        )
        .await
        .expect("delete response");
    let _ = write.shutdown().await;
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[tokio::test]
async fn runs_the_full_flow_and_persists_matching_history() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    let directory = tempfile::tempdir().expect("tempdir");
    let sessions = SessionStore::new(directory.path().join("sessions"));
    sessions.initialize().expect("initialize");
    let active = sessions.snapshot_of_active().expect("active session");
    let session_id = active.session.id.clone();

    let server_session = session_id.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("prompt accept");
        serve_prompt(stream, &server_session).await;
        let (stream, _) = listener.accept().await.expect("download accept");
        serve_download(stream).await;
        let (stream, _) = listener.accept().await.expect("delete accept");
        serve_delete(stream, &server_session).await;
    });

    sessions
        .save_attachment(&session_id, ATTACHMENT_ID, ATTACHMENT_BYTES)
        .expect("attachment");
    sessions
        .append_user_message(
            &session_id,
            "summarize the note",
            &[StoredAttachment {
                id: ATTACHMENT_ID.to_owned(),
                kind: "file".to_owned(),
                name: "notes.txt".to_owned(),
                mime: "text/plain".to_owned(),
                size: ATTACHMENT_BYTES.len() as u64,
            }],
        )
        .expect("user message");
    let assistant = sessions
        .begin_assistant_message(&session_id)
        .expect("assistant message");

    let attachment = PendingAttachment {
        id: ATTACHMENT_ID.to_owned(),
        name: "notes.txt".to_owned(),
        mime: "text/plain".to_owned(),
        size: ATTACHMENT_BYTES.len() as u64,
        data: ATTACHMENT_BYTES.to_vec(),
    };
    let (control, control_rx) = ui_response_channel();
    let control_for_frames = control.clone();
    let mut frames = Vec::new();
    let mut offer: Option<FileRef> = None;
    let session_for_frames = session_id.clone();
    let assistant_for_frames = assistant.id.clone();
    let sessions_for_frames = sessions.clone();

    run_exchange_full(
        port,
        &identity(),
        &session_id,
        "summarize the note",
        ExchangeTimeouts {
            handshake: Duration::from_secs(5),
            turn: Duration::from_secs(5),
        },
        &[attachment],
        |frame| {
            match &frame {
                ServerFrame::Delta { content } => sessions_for_frames.append_delta(
                    &session_for_frames,
                    &assistant_for_frames,
                    content,
                ),
                ServerFrame::Tool(call) => {
                    if let Ok(value) = serde_json::to_value(call) {
                        let _ = sessions_for_frames.append_tool_call(
                            &session_for_frames,
                            &assistant_for_frames,
                            value,
                        );
                    }
                }
                ServerFrame::FileRef(file) => {
                    offer = Some(file.clone());
                    let _ = sessions_for_frames.append_file_ref(
                        &session_for_frames,
                        &assistant_for_frames,
                        StoredFileRef {
                            id: file.id.clone(),
                            tool_call_id: "call-1".to_owned(),
                            name: file.name.clone(),
                            mime: file.mime.clone(),
                            size: file.size,
                            preview: file.preview.clone(),
                        },
                    );
                }
                ServerFrame::ToolWait(control) => {
                    let _ = control_for_frames.send(UiResponse {
                        request_id: control.request_id.clone(),
                        tool_call_id: control.tool_call_id.clone(),
                        response_type: "answer".to_owned(),
                        payload: serde_json::json!({ "value": "No" }),
                    });
                }
                ServerFrame::Done { metadata } => {
                    if let Some(metadata) = metadata {
                        let _ = sessions_for_frames.set_message_metadata(
                            &session_for_frames,
                            &assistant_for_frames,
                            metadata.clone(),
                        );
                    }
                    let _ = sessions_for_frames
                        .complete_assistant(&session_for_frames, &assistant_for_frames);
                }
                _ => {}
            }
            frames.push(frame);
        },
        Some(control_rx),
    )
    .await
    .expect("exchange");
    drop(control);

    assert!(matches!(frames[0], ServerFrame::Start { .. }));
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::Tool(call) if call.name == "prompt_user")));
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::ToolWait(_))));
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::ToolResult(_))));
    assert!(frames.iter().any(
        |frame| matches!(frame, ServerFrame::Delta { content } if content == "Here is the report.")
    ));
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::FileRef(_))));
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));

    let stored = sessions.get(&session_id).expect("stored session");
    assert_eq!(stored.messages.len(), 2);
    let user = &stored.messages[0];
    assert_eq!(user.content, "summarize the note");
    assert_eq!(
        user.attachments.as_ref().expect("attachments")[0].name,
        "notes.txt"
    );
    let reply = &stored.messages[1];
    assert_eq!(reply.content, "Here is the report.");
    assert_eq!(reply.status, MessageStatus::Complete);
    assert_eq!(
        reply.metadata.as_ref().expect("metadata")["model"],
        "hermes-test"
    );
    assert_eq!(
        reply.tool_calls.as_ref().expect("tool calls")[0]["name"],
        "prompt_user"
    );
    assert_eq!(reply.files.as_ref().expect("files")[0].name, "report.txt");
    assert_eq!(
        sessions.prompt_history(&session_id).expect("history"),
        vec!["summarize the note".to_owned()]
    );

    let destination = directory.path().join("report.txt");
    let downloaded = download_file(
        port,
        &identity(),
        &offer.expect("file offer"),
        &destination,
        None,
    )
    .await
    .expect("download");
    assert_eq!(downloaded, FILE_BYTES.len() as u64);
    assert_eq!(std::fs::read(&destination).expect("file"), FILE_BYTES);

    let renamed = sessions
        .rename(&session_id, "Renamed chat")
        .expect("rename");
    assert_eq!(renamed.title, "Renamed chat");
    assert_eq!(
        sessions.get(&session_id).expect("renamed").session.title,
        "Renamed chat"
    );

    assert_eq!(
        delete_session(port, &identity(), &session_id)
            .await
            .expect("delete"),
        SessionDeleteResult::Deleted
    );
    let fallback = sessions.delete(&session_id).expect("store delete");
    assert_ne!(fallback.id, session_id);
    assert_eq!(
        sessions.snapshot_of_active().expect("fallback").session.id,
        fallback.id
    );

    server.await.expect("server task");
}
