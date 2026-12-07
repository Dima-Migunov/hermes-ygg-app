use std::time::Duration;

use hermes_ygg_app_lib::client::{fetch_models, run_exchange, run_exchange_with, ExchangeTimeouts};
use hermes_ygg_app_lib::errors::ErrorCode;
use hermes_ygg_app_lib::identity::Identity;
use hermes_ygg_app_lib::protocol::{ServerFrame, MAX_FRAME_BYTES};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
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
            ServerFrame::Done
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
