use std::time::Duration;

use hermes_ygg_app_lib::client::{
    delete_session, download_file, download_file_with_timeout, fetch_commands, fetch_commands_with,
    fetch_models, probe_handshake, run_exchange, run_exchange_full, run_exchange_with,
    run_exchange_with_control, ui_response_channel, ExchangeTimeouts, PendingAttachment,
    SessionDeleteResult, UiResponse,
};
use hermes_ygg_app_lib::errors::ErrorCode;
use hermes_ygg_app_lib::identity::Identity;
use hermes_ygg_app_lib::protocol::{ServerFrame, MAX_FRAME_BYTES};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
const NONCE: &str = "abababababababababababababababababababababababababababababababab";

fn identity() -> Identity {
    Identity::from_key_hex(ZERO_KEY).expect("identity")
}

async fn bind() -> (TcpListener, u16) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    (listener, port)
}

async fn send_challenge(stream: &mut TcpStream) {
    stream
        .write_all(
            format!("{{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"{NONCE}\"}}\n").as_bytes(),
        )
        .await
        .expect("challenge");
}

/// Reads the client hello, verifies the signature, answers, and returns the prompt line.
async fn handshake(mut stream: TcpStream) -> (TcpStream, String) {
    send_challenge(&mut stream).await;
    let (read, mut write) = stream.split();
    let mut reader = BufReader::new(read);
    let mut hello = String::new();
    reader.read_line(&mut hello).await.expect("hello");
    let value: serde_json::Value = serde_json::from_str(hello.trim()).expect("hello json");
    assert_eq!(value["type"], "hello");
    assert_eq!(value["protocol"], 1);
    assert_eq!(value["nonce"], NONCE);
    let features = value["features"].as_array().expect("features");
    for name in [
        "models",
        "commands",
        "attachments",
        "generative-ui",
        "ui-control",
        "session-delete",
        "file-transfer",
    ] {
        assert!(
            features.iter().any(|item| item.as_str() == Some(name)),
            "client must advertise {name}"
        );
    }
    assert!(hermes_ygg_app_lib::identity::verify_signature(
        value["pubkey"].as_str().expect("pubkey"),
        NONCE,
        value["sig"].as_str().expect("sig"),
    ));
    write
        .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[]}\n")
        .await
        .expect("server hello");
    let mut prompt = String::new();
    reader.read_line(&mut prompt).await.expect("prompt");
    (stream, prompt)
}

#[tokio::test]
async fn streams_start_deltas_and_done() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut stream, prompt) = handshake(stream).await;
        let value: serde_json::Value = serde_json::from_str(prompt.trim()).expect("prompt json");
        assert_eq!(value["type"], "prompt");
        assert_eq!(value["session_id"], "default");
        assert_eq!(value["text"], "hello");
        stream
            .write_all(
                b"{\"type\":\"start\",\"session_id\":\"default\"}\n{\"type\":\"delta\",\"content\":\"Hel\"}\n{\"type\":\"delta\",\"content\":\"lo\"}\n{\"type\":\"done\"}\n",
            )
            .await
            .expect("frames");
    });

    let mut frames = Vec::new();
    run_exchange(port, &identity(), "default", "hello", |frame| {
        frames.push(frame)
    })
    .await
    .expect("exchange");
    assert_eq!(
        frames,
        vec![
            ServerFrame::Start {
                session_id: "default".to_owned()
            },
            ServerFrame::Delta {
                content: "Hel".to_owned()
            },
            ServerFrame::Delta {
                content: "lo".to_owned()
            },
            ServerFrame::Done { metadata: None }
        ]
    );
}

#[tokio::test]
async fn surfaces_an_unauthorized_hello() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"error\",\"message\":\"unauthorized\"}\n")
            .await
            .expect("error");
    });

    let error = run_exchange(port, &identity(), "default", "hello", |_| {})
        .await
        .expect_err("unauthorized");
    assert!(error.message.contains("/ygg_allow"));
}

#[tokio::test]
async fn maps_a_terminal_server_error() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut stream, _) = handshake(stream).await;
        stream
            .write_all(
                b"{\"type\":\"start\",\"session_id\":\"default\"}\n{\"type\":\"error\",\"message\":\"timeout\"}\n",
            )
            .await
            .expect("frames");
    });

    let mut frames = Vec::new();
    run_exchange(port, &identity(), "default", "hello", |frame| {
        frames.push(frame)
    })
    .await
    .expect("exchange");
    assert_eq!(
        frames,
        vec![
            ServerFrame::Start {
                session_id: "default".to_owned()
            },
            ServerFrame::Error {
                message: hermes_ygg_app_lib::protocol::map_server_error("timeout")
            }
        ]
    );
}

#[tokio::test]
async fn times_out_without_a_challenge() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.expect("accept");
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let timeouts = ExchangeTimeouts {
        handshake: Duration::from_millis(100),
        turn: Duration::from_millis(100),
    };
    let error = run_exchange_with(port, &identity(), "default", "hi", timeouts, |_| {})
        .await
        .expect_err("timeout");
    assert_eq!(error.code, ErrorCode::Timeout);
}

/// The turn budget is one absolute deadline (ygg-transport delta): a chunk that
/// arrives after it is cut off and never reaches the transcript.
#[tokio::test]
async fn a_chunk_after_the_turn_deadline_is_cut_off() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut stream, _prompt) = handshake(stream).await;
        stream
            .write_all(b"{\"type\":\"start\",\"session_id\":\"default\"}\n")
            .await
            .expect("start");
        stream
            .write_all(b"{\"type\":\"delta\",\"content\":\"first\"}\n")
            .await
            .expect("delta");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = stream
            .write_all(b"{\"type\":\"delta\",\"content\":\"late\"}\n")
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    });

    let timeouts = ExchangeTimeouts {
        handshake: Duration::from_secs(2),
        turn: Duration::from_millis(100),
    };
    let mut frames = Vec::new();
    let error = run_exchange_with(port, &identity(), "default", "hi", timeouts, |frame| {
        frames.push(frame)
    })
    .await
    .expect_err("turn deadline");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::Delta { content } if content == "first")));
    assert!(!frames
        .iter()
        .any(|frame| matches!(frame, ServerFrame::Delta { content } if content == "late")));
}

/// ygg-transport delta: a challenge dripped one byte at a time cannot renew
/// the 30-second handshake budget (shortened here so the test is fast), and no
/// frame from that exchange may reach the transcript callback.
#[tokio::test]
async fn a_slow_drip_challenge_fails_at_the_handshake_budget() {
    let (listener, port) = bind().await;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let challenge =
            format!("{{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"{NONCE}\"}}\n");
        for byte in challenge.as_bytes() {
            if stream.write_all(&[*byte]).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let timeouts = ExchangeTimeouts {
        handshake: Duration::from_millis(120),
        turn: Duration::from_millis(120),
    };
    let mut frames = 0usize;
    let error = run_exchange_with(port, &identity(), "default", "hi", timeouts, |_| {
        frames += 1
    })
    .await
    .expect_err("timeout");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(frames, 0, "no frame may reach the transcript callback");
    server.abort();
}

#[tokio::test]
async fn rejects_an_oversized_frame() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let _ = stream.write_all(&vec![b'a'; MAX_FRAME_BYTES + 1]).await;
    });

    let timeouts = ExchangeTimeouts {
        handshake: Duration::from_secs(2),
        turn: Duration::from_secs(2),
    };
    let error = run_exchange_with(port, &identity(), "default", "hi", timeouts, |_| {})
        .await
        .expect_err("oversized");
    assert_eq!(error.code, ErrorCode::Protocol);
}

#[tokio::test]
async fn rejects_a_malformed_challenge() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let _ = stream
            .write_all(b"{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"00\"}\n")
            .await;
    });

    let error = run_exchange(port, &identity(), "default", "hi", |_| {})
        .await
        .expect_err("malformed");
    assert_eq!(error.code, ErrorCode::Protocol);
}

#[tokio::test]
async fn fetches_the_model_catalog_after_hello() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"models\"]}\n")
            .await
            .expect("server hello");
        let mut request = String::new();
        reader.read_line(&mut request).await.expect("models");
        let value: serde_json::Value = serde_json::from_str(request.trim()).expect("json");
        assert_eq!(value["type"], "models");
        assert_eq!(value["session_id"], "default");
        write
            .write_all(
                b"{\"type\":\"models\",\"providers\":[{\"slug\":\"openai\",\"name\":\"OpenAI\",\"models\":[\"gpt-5.1\"],\"total_models\":1,\"is_current\":true}],\"current_model\":\"gpt-5.1\",\"current_provider\":\"openai\"}\n",
            )
            .await
            .expect("catalog");
    });

    let catalog = fetch_models(port, &identity(), "default")
        .await
        .expect("catalog");
    assert_eq!(catalog.current_model, "gpt-5.1");
    assert_eq!(catalog.providers[0].slug, "openai");
}

#[tokio::test]
async fn strips_mode_fields_unless_the_hello_advertises_model_modes() {
    for (hello_features, expect_modes) in [
        (r#"["models"]"#, false),
        (r#"["models","model_modes"]"#, true),
    ] {
        let (listener, port) = bind().await;
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            send_challenge(&mut stream).await;
            let (read, mut write) = stream.split();
            let mut reader = BufReader::new(read);
            let mut hello = String::new();
            reader.read_line(&mut hello).await.expect("hello");
            write
                .write_all(
                    format!(
                        "{{\"type\":\"hello\",\"protocol\":1,\"features\":{hello_features}}}\n"
                    )
                    .as_bytes(),
                )
                .await
                .expect("server hello");
            let mut request = String::new();
            reader.read_line(&mut request).await.expect("models");
            write
                .write_all(
                    b"{\"type\":\"models\",\"providers\":[{\"slug\":\"openai\",\"name\":\"OpenAI\",\"models\":[\"gpt-5.1\"],\"modes\":{\"gpt-5.1\":[\"instant\",\"thinking\"]},\"total_models\":1,\"is_current\":true}],\"current_model\":\"gpt-5.1\",\"current_provider\":\"openai\",\"current_mode\":\"thinking\"}\n",
                )
                .await
                .expect("catalog");
        });

        let catalog = fetch_models(port, &identity(), "default")
            .await
            .expect("catalog");
        if expect_modes {
            assert_eq!(
                catalog.providers[0].modes.as_ref().expect("modes")["gpt-5.1"],
                vec!["instant", "thinking"]
            );
            assert_eq!(catalog.current_mode.as_deref(), Some("thinking"));
        } else {
            assert_eq!(catalog.providers[0].modes, None);
            assert_eq!(catalog.current_mode, None);
        }
    }
}

#[tokio::test]
async fn refuses_models_when_the_server_does_not_advertise_them() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[]}\n")
            .await
            .expect("server hello");
    });

    let error = fetch_models(port, &identity(), "default")
        .await
        .expect_err("unsupported");
    assert!(error.message.contains("model selection"));
}

#[tokio::test]
async fn accepts_a_large_ui_frame_when_the_server_advertises_ui_control() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(
                b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"ui-control\",\"future-feature\"]}\n",
            )
            .await
            .expect("server hello");
        let mut prompt = String::new();
        reader.read_line(&mut prompt).await.expect("prompt");
        let pad = "x".repeat(100 * 1024);
        let frame = format!(
            "{{\"type\":\"tool_wait\",\"request_id\":\"r1\",\"tool_call_id\":\"c1\",\"mode\":\"prompt_user\",\"pad\":\"{pad}\"}}\n"
        );
        write
            .write_all(frame.as_bytes())
            .await
            .expect("large frame");
        write
            .write_all(b"{\"type\":\"start\",\"session_id\":\"default\"}\n{\"type\":\"done\"}\n")
            .await
            .expect("frames");
    });

    let mut frames = Vec::new();
    run_exchange(port, &identity(), "default", "hello", |frame| {
        frames.push(frame)
    })
    .await
    .expect("exchange");
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));
}

#[tokio::test]
async fn rejects_an_oversized_ui_frame_when_ui_control_is_not_negotiated() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut stream, _) = handshake(stream).await;
        let pad = "x".repeat(100 * 1024);
        let frame = format!(
            "{{\"type\":\"tool_wait\",\"request_id\":\"r1\",\"tool_call_id\":\"c1\",\"mode\":\"prompt_user\",\"pad\":\"{pad}\"}}\n"
        );
        stream.write_all(frame.as_bytes()).await.expect("frame");
    });

    let timeouts = ExchangeTimeouts {
        handshake: Duration::from_secs(2),
        turn: Duration::from_secs(2),
    };
    let error = run_exchange_with(port, &identity(), "default", "hi", timeouts, |_| {})
        .await
        .expect_err("oversized");
    assert_eq!(error.code, ErrorCode::Protocol);
}

#[tokio::test]
async fn forwards_tool_frames_and_done_metadata_in_order() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (mut stream, _) = handshake(stream).await;
        stream
            .write_all(
                b"{\"type\":\"start\",\"session_id\":\"default\"}\n\
                  {\"type\":\"tool\",\"id\":\"c1\",\"name\":\"read_file\",\"arguments\":{\"path\":\"/tmp/x\"}}\n\
                  {\"type\":\"delta\",\"content\":\"Reading\"}\n\
                  {\"type\":\"done\",\"metadata\":{\"schema\":1,\"generated_at\":\"2026-12-08T10:00:00.000Z\",\"latency_ms\":5}}\n",
            )
            .await
            .expect("frames");
    });

    let mut frames = Vec::new();
    run_exchange(port, &identity(), "default", "hello", |frame| {
        frames.push(frame)
    })
    .await
    .expect("exchange");
    assert!(matches!(frames[0], ServerFrame::Start { .. }));
    assert!(matches!(frames[1], ServerFrame::Tool(_)));
    assert!(matches!(frames[2], ServerFrame::Delta { .. }));
    assert!(matches!(frames[3], ServerFrame::Done { metadata: Some(_) }));
}

#[tokio::test]
async fn sends_a_correlated_ui_response_on_the_prompt_connection() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"ui-control\"]}\n")
            .await
            .expect("server hello");
        let mut prompt = String::new();
        reader.read_line(&mut prompt).await.expect("prompt");
        write
            .write_all(
                b"{\"type\":\"start\",\"session_id\":\"default\"}\n\
                  {\"type\":\"tool\",\"id\":\"c1\",\"name\":\"prompt_user\",\"arguments\":{},\"mode\":\"prompt_user\",\"request_id\":\"r1\"}\n\
                  {\"type\":\"tool_wait\",\"request_id\":\"r1\",\"tool_call_id\":\"c1\",\"mode\":\"prompt_user\"}\n",
            )
            .await
            .expect("frames");
        let mut response = String::new();
        reader.read_line(&mut response).await.expect("ui response");
        let value: serde_json::Value = serde_json::from_str(response.trim()).expect("json");
        assert_eq!(value["type"], "ui_response");
        assert_eq!(value["request_id"], "r1");
        assert_eq!(value["tool_call_id"], "c1");
        assert_eq!(value["response_type"], "answer");
        assert_eq!(value["payload"]["value"], "yes");
        write
            .write_all(
                b"{\"type\":\"tool_result\",\"request_id\":\"r1\",\"tool_call_id\":\"c1\",\"mode\":\"prompt_user\"}\n\
                  {\"type\":\"done\"}\n",
            )
            .await
            .expect("frames");
    });

    let (sender, receiver) = ui_response_channel();
    let mut frames = Vec::new();
    run_exchange_with_control(
        port,
        &identity(),
        "default",
        "hello",
        ExchangeTimeouts::default(),
        |frame| {
            if let ServerFrame::Tool(call) = &frame {
                if let Some(request_id) = &call.request_id {
                    sender
                        .send(UiResponse {
                            request_id: request_id.clone(),
                            tool_call_id: call.id.clone().unwrap_or_default(),
                            response_type: "answer".to_owned(),
                            payload: serde_json::json!({"value": "yes"}),
                        })
                        .expect("send response");
                }
            }
            frames.push(frame);
        },
        Some(receiver),
    )
    .await
    .expect("exchange");

    assert!(matches!(frames[0], ServerFrame::Start { .. }));
    assert!(matches!(frames[1], ServerFrame::Tool(_)));
    assert!(matches!(frames[2], ServerFrame::ToolWait(_)));
    assert!(matches!(frames[3], ServerFrame::ToolResult(_)));
    assert!(matches!(frames[4], ServerFrame::Done { .. }));
}

#[tokio::test]
async fn fetches_the_command_catalog_after_hello() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"commands\"]}\n")
            .await
            .expect("server hello");
        let mut request = String::new();
        reader.read_line(&mut request).await.expect("commands");
        let value: serde_json::Value = serde_json::from_str(request.trim()).expect("json");
        assert_eq!(value["type"], "commands");
        assert_eq!(value["session_id"], "default");
        write
            .write_all(
                b"{\"type\":\"commands\",\"commands\":[{\"name\":\"model\",\"description\":\"Switch model\",\"args_hint\":\"<model>\"}]}\n",
            )
            .await
            .expect("catalog");
    });

    let catalog = fetch_commands(port, &identity(), "default")
        .await
        .expect("catalog");
    assert_eq!(catalog.commands[0].name, "model");
}

#[tokio::test]
async fn deletes_an_agent_session_and_reports_absence() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"session-delete\"]}\n")
            .await
            .expect("server hello");
        let mut request = String::new();
        reader.read_line(&mut request).await.expect("delete");
        let value: serde_json::Value = serde_json::from_str(request.trim()).expect("json");
        assert_eq!(value["type"], "delete_session");
        write
            .write_all(
                b"{\"type\":\"delete_session\",\"session_id\":\"default\",\"deleted\":false}\n",
            )
            .await
            .expect("response");
    });

    assert_eq!(
        delete_session(port, &identity(), "default")
            .await
            .expect("delete"),
        SessionDeleteResult::AlreadyAbsent
    );
}

#[tokio::test]
async fn reports_unsupported_session_deletion_without_a_request() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (_stream, _prompt) = handshake(stream).await;
    });

    assert_eq!(
        delete_session(port, &identity(), "default")
            .await
            .expect("delete"),
        SessionDeleteResult::Unsupported
    );
}

#[tokio::test]
async fn uploads_declared_attachments_after_the_prompt_line() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"attachments\"]}\n")
            .await
            .expect("server hello");
        let mut prompt = String::new();
        reader.read_line(&mut prompt).await.expect("prompt");
        let value: serde_json::Value = serde_json::from_str(prompt.trim()).expect("json");
        assert_eq!(value["attachments"][0]["id"], "a1");
        assert_eq!(value["attachments"][0]["size"], 3);
        let mut data = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.expect("chunk");
            let value: serde_json::Value = serde_json::from_str(line.trim()).expect("json");
            assert_eq!(value["type"], "attachment");
            let bytes = {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD
                    .decode(value["data"].as_str().expect("data"))
                    .expect("base64")
            };
            data.extend(bytes);
            if data.len() == 3 {
                break;
            }
        }
        assert_eq!(data, b"abc");
        write
            .write_all(b"{\"type\":\"start\",\"session_id\":\"default\"}\n{\"type\":\"done\"}\n")
            .await
            .expect("frames");
    });

    let attachments = vec![PendingAttachment {
        id: "a1".to_owned(),
        name: "a.txt".to_owned(),
        mime: "text/plain".to_owned(),
        size: 3,
        data: b"abc".to_vec(),
    }];
    let mut frames = Vec::new();
    run_exchange_full(
        port,
        &identity(),
        "default",
        "hi",
        ExchangeTimeouts::default(),
        &attachments,
        |frame| frames.push(frame),
        None,
    )
    .await
    .expect("exchange");
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));
}

#[tokio::test]
async fn rejects_an_attachment_whose_size_does_not_match_its_bytes() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.expect("accept");
    });
    let attachments = vec![PendingAttachment {
        id: "a1".to_owned(),
        name: "a.txt".to_owned(),
        mime: "text/plain".to_owned(),
        size: 10,
        data: b"abc".to_vec(),
    }];
    let error = run_exchange_full(
        port,
        &identity(),
        "default",
        "hi",
        ExchangeTimeouts::default(),
        &attachments,
        |_| {},
        None,
    )
    .await
    .expect_err("mismatch");
    assert_eq!(error.code, ErrorCode::Configuration);
}

async fn serve_file(mut stream: tokio::net::TcpStream, chunks: Vec<(u64, &'static [u8], bool)>) {
    send_challenge(&mut stream).await;
    let (read, mut write) = stream.split();
    let mut reader = BufReader::new(read);
    let mut hello = String::new();
    reader.read_line(&mut hello).await.expect("hello");
    write
        .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"file-transfer\"]}\n")
        .await
        .expect("server hello");
    let mut request = String::new();
    reader.read_line(&mut request).await.expect("file_get");
    for (offset, data, eof) in chunks {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(data);
        let line = format!(
            "{{\"type\":\"file_data\",\"file_id\":\"file-1\",\"offset\":{offset},\"data\":\"{encoded}\",\"eof\":{eof}}}\n"
        );
        write.write_all(line.as_bytes()).await.expect("chunk");
    }
}

fn offer(content: &[u8]) -> hermes_ygg_app_lib::protocol::FileRef {
    use sha2::Digest;
    let digest: String = sha2::Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    hermes_ygg_app_lib::protocol::FileRef {
        id: "file-1".to_owned(),
        name: "report.txt".to_owned(),
        mime: "text/plain".to_owned(),
        size: content.len() as u64,
        sha256: Some(digest),
        preview: None,
    }
}

#[tokio::test]
async fn downloads_a_file_and_verifies_its_hash() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        serve_file(stream, vec![(0, b"hello ", false), (6, b"world", true)]).await;
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let size = download_file(
        port,
        &identity(),
        &offer(b"hello world"),
        &destination,
        None,
    )
    .await
    .expect("download");
    assert_eq!(size, 11);
    assert_eq!(std::fs::read(&destination).expect("read"), b"hello world");
}

#[tokio::test]
async fn resumes_a_partial_download_from_an_offset() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        serve_file(stream, vec![(6, b"world", true)]).await;
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    std::fs::write(&destination, b"hello ").expect("partial");
    let size = download_file(
        port,
        &identity(),
        &offer(b"hello world"),
        &destination,
        None,
    )
    .await
    .expect("download");
    assert_eq!(size, 11);
    assert_eq!(std::fs::read(&destination).expect("read"), b"hello world");
}

#[tokio::test]
async fn asks_the_caller_to_discard_when_the_server_sends_too_much() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        serve_file(stream, vec![(0, b"hello world!", true)]).await;
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let mut discarded = false;
    let error = download_file_with_timeout(
        port,
        &identity(),
        &offer(b"hello world"),
        &destination,
        None,
        Duration::from_secs(5),
        || discarded = true,
        |_| {},
    )
    .await
    .expect_err("excess");
    assert_eq!(error.code, ErrorCode::Protocol);
    assert_eq!(
        error.message,
        "The server sent more data than the file offer declared."
    );
    assert!(
        discarded,
        "the cleanup hook must run for a rejected transfer"
    );
    assert!(
        destination.exists(),
        "the transfer must not delete the file itself"
    );
}

#[tokio::test]
async fn measures_the_signed_hello_round_trip_and_reports_capabilities() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(
                b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"commands\",\"models\"]}\n",
            )
            .await
            .expect("server hello");
    });

    let info = probe_handshake(port, &identity(), ExchangeTimeouts::default())
        .await
        .expect("probe");
    assert!(info.rtt_ms < 5_000);
    assert!(info.capabilities.commands);
    assert!(info.capabilities.models);
    assert!(!info.capabilities.attachments);
}

#[tokio::test]
async fn times_out_when_the_command_catalog_never_arrives() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"commands\"]}\n")
            .await
            .expect("server hello");
        let mut request = String::new();
        reader.read_line(&mut request).await.expect("commands");
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let error = fetch_commands_with(
        port,
        &identity(),
        "default",
        ExchangeTimeouts {
            handshake: Duration::from_millis(200),
            turn: Duration::from_millis(200),
        },
    )
    .await
    .expect_err("timeout");
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[tokio::test]
async fn stops_a_stalled_download_and_keeps_the_partial_file() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        send_challenge(&mut stream).await;
        let (read, mut write) = stream.split();
        let mut reader = BufReader::new(read);
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"file-transfer\"]}\n")
            .await
            .expect("server hello");
        let mut request = String::new();
        reader.read_line(&mut request).await.expect("file_get");
        write
            .write_all(b"{\"type\":\"file_data\",\"file_id\":\"file-1\",\"offset\":0,\"data\":\"aGVsbG8g\",\"eof\":false}\n")
            .await
            .expect("chunk");
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let error = download_file_with_timeout(
        port,
        &identity(),
        &offer(b"hello world"),
        &destination,
        None,
        Duration::from_millis(200),
        || {},
        |_| {},
    )
    .await
    .expect_err("stalled");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(std::fs::read(&destination).expect("partial"), b"hello ");
}

#[tokio::test]
async fn asks_the_caller_to_discard_when_the_hash_does_not_match() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        serve_file(stream, vec![(0, b"hello world", true)]).await;
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let mut wrong = offer(b"hello world");
    wrong.sha256 = Some("0".repeat(64));
    let mut discarded = false;
    let error = download_file_with_timeout(
        port,
        &identity(),
        &wrong,
        &destination,
        None,
        Duration::from_secs(5),
        || discarded = true,
        |_| {},
    )
    .await
    .expect_err("hash");
    assert_eq!(error.code, ErrorCode::Protocol);
    assert_eq!(
        error.message,
        "The downloaded file failed its SHA-256 check."
    );
    assert!(
        discarded,
        "the cleanup hook must run for a rejected transfer"
    );
    assert!(
        destination.exists(),
        "the transfer must not delete the file itself"
    );
}

async fn binary_expect(
    mut stream: TcpStream,
    expected_offset: u64,
) -> tokio::net::tcp::OwnedWriteHalf {
    send_challenge(&mut stream).await;
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut hello = String::new();
    reader.read_line(&mut hello).await.expect("hello");
    write
        .write_all(
            b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"file-transfer\",\"file-transfer-binary\"]}\n",
        )
        .await
        .expect("server hello");
    let mut request = String::new();
    reader.read_line(&mut request).await.expect("file_get");
    let value: serde_json::Value = serde_json::from_str(request.trim()).expect("request json");
    assert_eq!(value["type"], "file_get");
    assert_eq!(value["offset"], expected_offset);
    write
}

fn binary_header(offset: u64, size: u64) -> Vec<u8> {
    format!(
        "{{\"type\":\"file_data_start\",\"file_id\":\"file-1\",\"offset\":{offset},\"size\":{size},\"remaining\":{}}}\n",
        size - offset
    )
    .into_bytes()
}

fn binary_content() -> Vec<u8> {
    (0u16..=255)
        .map(|byte| byte as u8)
        .cycle()
        .take(100_003)
        .collect()
}

#[tokio::test]
async fn downloads_a_binary_file_and_verifies_its_hash() {
    let content = binary_content();
    let (listener, port) = bind().await;
    let server_content = content.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 0).await;
        let mut response = binary_header(0, server_content.len() as u64);
        response.extend_from_slice(&server_content);
        write.write_all(&response).await.expect("payload");
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let size = download_file(port, &identity(), &offer(&content), &destination, None)
        .await
        .expect("download");
    assert_eq!(size, content.len() as u64);
    assert_eq!(std::fs::read(&destination).expect("read"), content);
}

#[tokio::test]
async fn resumes_a_binary_download_from_an_offset() {
    let content = binary_content();
    let (listener, port) = bind().await;
    let server_content = content.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 1000).await;
        let mut response = binary_header(1000, server_content.len() as u64);
        response.extend_from_slice(&server_content[1000..]);
        write.write_all(&response).await.expect("payload");
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    std::fs::write(&destination, &content[..1000]).expect("partial");
    let size = download_file(port, &identity(), &offer(&content), &destination, None)
        .await
        .expect("download");
    assert_eq!(size, content.len() as u64);
    assert_eq!(std::fs::read(&destination).expect("read"), content);
}

#[tokio::test]
async fn binary_short_stream_keeps_the_partial_file_and_resumes() {
    let content = binary_content();
    let (listener, port) = bind().await;
    let server_content = content.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 0).await;
        let mut response = binary_header(0, server_content.len() as u64);
        response.extend_from_slice(&server_content[..5000]);
        write.write_all(&response).await.expect("prefix");
        drop(write);
        let (stream, _) = listener.accept().await.expect("second accept");
        let mut write = binary_expect(stream, 5000).await;
        let mut response = binary_header(5000, server_content.len() as u64);
        response.extend_from_slice(&server_content[5000..]);
        write.write_all(&response).await.expect("suffix");
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let error = download_file(port, &identity(), &offer(&content), &destination, None)
        .await
        .expect_err("truncated");
    assert_eq!(error.code, ErrorCode::ConnectionClosed);
    assert_eq!(
        std::fs::read(&destination).expect("partial"),
        content[..5000]
    );
    let size = download_file(port, &identity(), &offer(&content), &destination, None)
        .await
        .expect("resume");
    assert_eq!(size, content.len() as u64);
    assert_eq!(std::fs::read(&destination).expect("read"), content);
}

#[tokio::test]
async fn rejects_a_tampered_binary_download() {
    let content = binary_content();
    let (listener, port) = bind().await;
    let mut tampered = content.clone();
    tampered[42] ^= 0xff;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 0).await;
        let mut response = binary_header(0, tampered.len() as u64);
        response.extend_from_slice(&tampered);
        write.write_all(&response).await.expect("payload");
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let mut discarded = false;
    let error = download_file_with_timeout(
        port,
        &identity(),
        &offer(&content),
        &destination,
        None,
        Duration::from_secs(5),
        || discarded = true,
        |_| {},
    )
    .await
    .expect_err("tampered");
    assert_eq!(error.code, ErrorCode::Protocol);
    assert!(
        discarded,
        "the cleanup hook must run for a rejected transfer"
    );
    assert!(
        destination.exists(),
        "the transfer must not delete the file itself"
    );
}

#[tokio::test]
async fn binary_refusal_writes_no_payload() {
    let content = binary_content();
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 0).await;
        write
            .write_all(b"{\"type\":\"error\",\"message\":\"file_unavailable\"}\n")
            .await
            .expect("refusal");
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let error = download_file(port, &identity(), &offer(&content), &destination, None)
        .await
        .expect_err("refused");
    assert_eq!(error.code, ErrorCode::Server);
    assert_eq!(std::fs::read(&destination).expect("empty"), b"");
}

#[tokio::test]
async fn binary_invalid_first_line_fails_without_assembly() {
    let content = binary_content();
    let (listener, port) = bind().await;
    let server_content = content.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 0).await;
        let mut response = b"garbage-line\n".to_vec();
        response.extend_from_slice(&server_content);
        write.write_all(&response).await.expect("garbage");
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let error = download_file(port, &identity(), &offer(&content), &destination, None)
        .await
        .expect_err("garbage");
    assert_eq!(error.code, ErrorCode::Protocol);
    assert_eq!(std::fs::read(&destination).expect("empty"), b"");
}

#[tokio::test]
async fn stops_a_stalled_binary_download_and_keeps_the_partial_file() {
    let content = binary_content();
    let (listener, port) = bind().await;
    let server_content = content.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut write = binary_expect(stream, 0).await;
        let mut response = binary_header(0, server_content.len() as u64);
        response.extend_from_slice(&server_content[..5000]);
        write.write_all(&response).await.expect("prefix");
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let destination = directory.path().join("report.txt");
    let error = download_file_with_timeout(
        port,
        &identity(),
        &offer(&content),
        &destination,
        None,
        Duration::from_millis(200),
        || {},
        |_| {},
    )
    .await
    .expect_err("stalled");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(
        std::fs::read(&destination).expect("partial"),
        content[..5000]
    );
}

#[tokio::test]
async fn keeps_the_write_half_open_when_there_is_no_control_task() {
    let (listener, port) = bind().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (stream, _prompt) = handshake(stream).await;
        let (mut read, mut write) = stream.into_split();

        // A model switch uses `run_exchange` (no UI control task). The client
        // must keep its write half open; an early EOF makes the gateway treat
        // the turn as cancelled and close the stream without a response.
        let mut buffer = [0u8; 1];
        let early = tokio::time::timeout(Duration::from_millis(200), read.read(&mut buffer)).await;
        assert!(early.is_err(), "client half-closed before the response");

        write
            .write_all(
                b"{\"type\":\"start\",\"session_id\":\"default\"}\n{\"type\":\"delta\",\"content\":\"ok\"}\n{\"type\":\"done\"}\n",
            )
            .await
            .expect("frames");
    });

    let mut frames = Vec::new();
    run_exchange(port, &identity(), "default", "hello", |frame| {
        frames.push(frame)
    })
    .await
    .expect("exchange");
    assert!(matches!(frames.last(), Some(ServerFrame::Done { .. })));
}
