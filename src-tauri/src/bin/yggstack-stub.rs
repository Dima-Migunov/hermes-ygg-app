//! Test double for the pinned `yggstack` executable.

use std::io::Write;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
const ZERO_PUBLIC: &str = "3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
const ZERO_ADDRESS: &str = "202:24ae:c219:8a4a:de94:eae2:b97e:ac87";

async fn answer_handshake(mut socket: tokio::net::TcpStream) {
    const CHALLENGE: &str = concat!(
        "{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "\"}\n"
    );
    if socket.write_all(CHALLENGE.as_bytes()).await.is_err() {
        return;
    }
    let mut reader = BufReader::new(socket);
    let mut hello = String::new();
    match reader.read_line(&mut hello).await {
        Ok(0) | Err(_) => return,
        Ok(_) => {}
    }
    let hello = "{\"type\":\"hello\",\"protocol\":1,\"features\":[]}\n";
    let _ = reader.get_mut().write_all(hello.as_bytes()).await;
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if let Ok(log) = std::env::var("YGG_STUB_ARGS") {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(file, "{}", args.join(" "));
        }
    }

    if args.iter().any(|arg| arg == "-genconf") {
        println!(
            "{{\"PrivateKey\":\"{}\"}}",
            std::env::var("YGG_STUB_KEY").unwrap_or_else(|_| ZERO_KEY.to_owned())
        );
        return;
    }
    if args.iter().any(|arg| arg == "-publickey") {
        println!("{ZERO_PUBLIC}");
        return;
    }
    if args.iter().any(|arg| arg == "-address") {
        println!("{ZERO_ADDRESS}");
        return;
    }

    if let Ok(milliseconds) = std::env::var("YGG_STUB_EXIT_AFTER_MS") {
        if let Ok(milliseconds) = milliseconds.parse::<u64>() {
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(milliseconds)).await;
                std::process::exit(0);
            });
        }
    }

    let mapping = args
        .windows(2)
        .find(|pair| pair[0] == "-local-tcp")
        .map(|pair| pair[1].clone());

    // Lets a test keep the mapping unreachable: the node runs but never binds.
    if std::env::var("YGG_STUB_NO_LISTEN").is_ok() {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    }

    if let Some(mapping) = mapping {
        let port = mapping
            .strip_prefix("127.0.0.1:")
            .and_then(|rest| rest.split(':').next())
            .and_then(|port| port.parse::<u16>().ok())
            .expect("the mapping starts with 127.0.0.1:<port>");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("bind the local mapping");
        let silent_first = std::env::var("YGG_STUB_SILENT_ACCEPTS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let silent_after = std::env::var("YGG_STUB_SILENT_AFTER")
            .ok()
            .and_then(|value| value.parse::<u64>().ok());
        let mut accepted: u64 = 0;
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                continue;
            };
            accepted += 1;
            let silent =
                accepted <= silent_first || silent_after.is_some_and(|limit| accepted > limit);
            if silent {
                // Hold the connection open without answering the challenge.
                tokio::spawn(async move {
                    let _held = socket;
                    tokio::time::sleep(std::time::Duration::from_secs(3_600)).await;
                });
                continue;
            }
            tokio::spawn(async move {
                answer_handshake(socket).await;
            });
        }
    }

    loop {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}
