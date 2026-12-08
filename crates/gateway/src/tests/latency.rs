use std::{hint::black_box, path::PathBuf, time::Instant};

use serde_json::json;
use strapd_core::sanitize::{Selection, Vault, VaultView, tokenize};

use crate::{
    protocol::Provider,
    response::{self, Stream},
    session::Session,
};

fn measure(name: &str, elapsed: &mut [f64]) {
    elapsed.sort_unstable_by(f64::total_cmp);
    let n = elapsed.len();
    println!(
        "{name}: p50 {:.3} µs, p99 {:.3} µs (n={n})",
        elapsed[n / 2],
        elapsed[(n * 99).div_ceil(100) - 1]
    );
}

fn body(provider: Provider, size: usize) -> String {
    let messages: Vec<_> = (0..size / 4096)
        .map(|index| {
            let mut text = format!("entry {index}: ");
            text.push_str(&"ordinary gateway fixture output ".repeat(119));
            text.push_str(" password=FixturePassword418");
            let kind = match provider {
                Provider::Anthropic => "text",
                Provider::Responses => "input_text",
            };
            json!({"role":"user","type":"message","content":[{"type":kind,"text":text}]})
        })
        .collect();
    let mut input = match provider {
        Provider::Anthropic => json!({"messages":messages,"zz_padding":""}),
        Provider::Responses => json!({"input":messages,"zz_padding":""}),
    }
    .to_string();
    let space = size - input.len();
    input.insert_str(input.len() - 2, &"x".repeat(space));
    assert_eq!(input.len(), size);
    input
}

#[test]
#[ignore = "Run in release mode with the fixture directory for gateway latency measurements"]
fn processing() {
    let root =
        PathBuf::from(std::env::var_os("STRAPD_GATEWAY_FIXTURES").expect("fixture directory"));
    for (provider, capture) in [
        (Provider::Anthropic, "live-f2abb5eb"),
        (Provider::Responses, "codex-da27da98"),
    ] {
        let streams: Vec<_> = std::fs::read_dir(root.join(capture))
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "sse"))
            .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
            .collect();
        let mut vault = Vault::default();
        tokenize(
            "DB_PASSWORD=FixtureUpdated429\nSERVICE_API_KEY=sk_test_fixtureOnlyGenerated073918287\nDB_PASSWORD=FixturePassword418\nDATABASE_URL=postgres://fixture_user:FixtureDatabase943@db.invalid:5432/fixture",
            Selection::ALL, &mut vault,
        ).unwrap();
        let snapshot = vault.to_bytes().unwrap();
        let view = VaultView::new(&snapshot).unwrap();
        let mut elapsed = Vec::new();
        for _ in 0..80 {
            for stream in &streams {
                let mut restore = Stream::new(provider);
                for event in stream.split_inclusive("\n\n") {
                    let start = Instant::now();
                    assert_eq!(response::frame_end(event.as_bytes()), Some(event.len()));
                    black_box(restore.event(black_box(event), &view).unwrap());
                    elapsed.push(start.elapsed().as_secs_f64() * 1e6);
                }
            }
        }
        measure(&format!("{provider:?} SSE replay"), &mut elapsed);

        let one = body(provider, 1024 * 1024);
        let mut session = Session::new(Vault::default(), [8; 32]);
        let run = |session: &mut Session, input: &str| {
            black_box(
                session
                    .redact(provider, input, |_, _| Ok::<(), &'static str>(()))
                    .unwrap(),
            );
        };
        run(&mut session, &one);
        let mut warm = Vec::new();
        for _ in 0..2000 {
            let start = Instant::now();
            run(&mut session, &one);
            warm.push(start.elapsed().as_secs_f64() * 1e6);
        }
        measure(&format!("{provider:?} warm 1 MiB"), &mut warm);

        for (label, request) in [
            ("4 KiB", body(provider, 4 * 1024)),
            ("1 MiB", one),
            ("4 MiB", body(provider, 4 * 1024 * 1024)),
        ] {
            let mut cold = Vec::new();
            for _ in 0..100 {
                let mut session = Session::new(Vault::default(), [8; 32]);
                let start = Instant::now();
                run(&mut session, &request);
                cold.push(start.elapsed().as_secs_f64() * 1e6);
            }
            measure(&format!("{provider:?} cold {label}"), &mut cold);
        }
    }
}

#[tokio::test]
#[ignore = "Release loopback benchmark against an in-process mock"]
async fn loopback() {
    use std::sync::{Arc, Mutex};

    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = super::proxy::mock(requests).await;
    let (base, stop, server) = super::proxy::gateway(Provider::Anthropic, &upstream).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let urls = [
        format!("{upstream}/v1/messages"),
        format!("{base}/v1/messages"),
    ];
    let mut times = [Vec::new(), Vec::new()];
    let body = r#"{"messages":[{"role":"user","content":"password=FixturePassword418"}]}"#;
    for turn in 0..1050 {
        for index in [turn % 2, (turn + 1) % 2] {
            let start = Instant::now();
            let response = client
                .post(&urls[index])
                .header("x-claude-code-session-id", "loopback")
                .body(body)
                .send()
                .await
                .unwrap();
            assert!(response.status().is_success());
            assert!(!response.bytes().await.unwrap().is_empty());
            if turn >= 50 {
                times[index].push(start.elapsed().as_secs_f64() * 1e6);
            }
        }
    }
    measure("Direct mock", &mut times[0]);
    measure("Gateway and mock", &mut times[1]);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}
