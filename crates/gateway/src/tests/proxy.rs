use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, StatusCode, body::Incoming};
use hyper_util::rt::TokioIo;
use serde_json::json;
use tokio::{net::TcpListener, sync::oneshot};

use crate::{
    protocol::Provider,
    proxy::{HEADER_TIMEOUT, Proxy, REQUEST_BODY_TIMEOUT},
    registry::{Registry, SessionMode},
};

#[tokio::test]
async fn messages_route_splices_history_and_rejects_bad_requests() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests.clone()).await;
    let (base, stop, server) = gateway(Provider::Anthropic, &upstream).await;
    let client = reqwest::Client::new();
    let path = format!("{base}/v1/messages");
    let raw = r#"{ "messages": [{"content":"password=FixturePass418"},{"content":"also FixturePass418"},{"content":[{"type":"document","source":{"type":"url","url":"https://example.test/FixtureAttachment"}},{"signature":"[PASSWORD_1]","thinking":"[PASSWORD_1]","type":"thinking"}]}], "extra": 1e3 }"#;
    let expected = raw.replace("FixturePass418", "[PASSWORD_1]");
    for _ in 0..2 {
        let response = client
            .post(&path)
            .header("x-claude-code-session-id", "test")
            .body(raw)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.text().await.unwrap().contains("FixturePass418"));
    }

    for invalid in [
        r#"{"messages":{"content":"password=FixturePass418"}}"#,
        r#"{"messages":[{"content":[["password=FixturePass418"]]}]}"#,
        r#"{"messages":[{"content":[{"type":"thinking","type":"text","text":"password=FixturePass418"}]}]}"#,
        "{\"messages\":[],",
    ] {
        let response = client
            .post(&path)
            .header("x-claude-code-session-id", "test")
            .body(invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!response.text().await.unwrap().contains("FixturePass418"));
    }
    let response = client
        .post(&path)
        .header("content-encoding", "gzip")
        .body(raw)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let response = client
        .post(format!("{base}/unknown"))
        .body(raw)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = client
        .post(format!("{path}?redirect=1"))
        .header("x-claude-code-session-id", "test")
        .body(raw)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert!(!response.headers().contains_key("location"));
    assert!(!response.text().await.unwrap().contains("FixturePass418"));
    let without_prefix = reqwest::Url::parse(&base)
        .unwrap()
        .join("/v1/messages")
        .unwrap();
    let response = client.post(without_prefix).body(raw).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["connection"], "close");
    assert_eq!(
        *requests.lock().unwrap(),
        [expected.clone(), expected.clone(), expected]
    );
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

#[tokio::test]
async fn tokenized_requests_cannot_switch_session_modes() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests.clone()).await;
    let client = reqwest::Client::new();
    for mode in [
        SessionMode::Header,
        SessionMode::Process,
        SessionMode::Project("test-project".into()),
    ] {
        let use_header = matches!(mode, SessionMode::Header);
        let (base, stop, server) = start_gateway(Provider::Anthropic, &upstream, mode).await;
        let messages = r#"{"messages":[{"content":"password=FixturePass418"}]}"#;
        let history = r#"{"messages":[{"content":"Use FixturePass418"}]}"#;
        for (path, body, add_header, expected) in [
            ("/v1/messages", messages, use_header, StatusCode::OK),
            (
                "/v1/messages/count_tokens",
                history,
                !use_header,
                StatusCode::BAD_REQUEST,
            ),
            (
                "/v1/messages/count_tokens",
                history,
                use_header,
                StatusCode::OK,
            ),
        ] {
            let mut request = client.post(format!("{base}{path}")).body(body);
            if add_header {
                request = request.header("x-claude-code-session-id", "test");
            }
            assert_eq!(request.send().await.unwrap().status(), expected);
        }
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    assert!(requests.iter().all(|body| body.contains("[PASSWORD_1]")));
    assert!(requests.iter().all(|body| !body.contains("FixturePass418")));
    mock.abort();
}

#[tokio::test]
async fn idle_client_connection_closes_without_stopping_gateway() {
    use std::time::Duration;
    use tokio::{io::AsyncReadExt, net::TcpStream, time::timeout};

    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests).await;
    let (base, stop, server) = gateway(Provider::Anthropic, &upstream).await;
    let url = reqwest::Url::parse(&base).unwrap();
    let mut socket = TcpStream::connect(("127.0.0.1", url.port().unwrap()))
        .await
        .unwrap();
    let mut reply = Vec::new();
    timeout(
        HEADER_TIMEOUT + Duration::from_secs(2),
        socket.read_to_end(&mut reply),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(reply.is_empty() || reply.starts_with(b"HTTP/1.1 408"));
    assert_eq!(
        reqwest::get(format!("{base}/models"))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

#[tokio::test]
async fn a_full_listener_refuses_new_connections_and_recovers_capacity() {
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };

    let (upstream, mock) = mock(Arc::new(Mutex::new(Vec::new()))).await;
    let proxy = Proxy::new(
        Provider::Anthropic,
        &upstream,
        Registry::new(None, SessionMode::Header).unwrap(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = proxy.base_url(&listener).unwrap();
    let (stop, shutdown) = oneshot::channel();
    let server = tokio::spawn(proxy.serve_with_capacity(listener, shutdown, 1));
    let url = reqwest::Url::parse(&base).unwrap();
    let deadline = Duration::from_secs(5);

    let mut existing = TcpStream::connect(address).await.unwrap();
    let request = format!(
        "GET {}/models HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        url.path()
    );
    existing.write_all(request.as_bytes()).await.unwrap();
    let mut header = [0; 12];
    timeout(deadline, existing.read_exact(&mut header))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&header, b"HTTP/1.1 200");

    let mut excess = TcpStream::connect(address).await.unwrap();
    let mut excess_reply = Vec::new();
    timeout(deadline, excess.read_to_end(&mut excess_reply))
        .await
        .unwrap()
        .unwrap();
    assert!(excess_reply.is_empty());

    existing.shutdown().await.unwrap();
    timeout(deadline, existing.read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{base}/models");
    let reply = timeout(deadline, async {
        loop {
            if let Ok(reply) = client.get(&url).send().await {
                break reply;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(reply.status(), StatusCode::OK);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

#[tokio::test]
async fn incomplete_request_body_returns_a_timeout() {
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };

    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests.clone()).await;
    let (base, stop, server) = gateway(Provider::Anthropic, &upstream).await;
    let url = reqwest::Url::parse(&base).unwrap();
    let mut socket = TcpStream::connect(("127.0.0.1", url.port().unwrap()))
        .await
        .unwrap();
    let request = format!(
        "POST {}/v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\n{{",
        url.path()
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    timeout(
        REQUEST_BODY_TIMEOUT + Duration::from_secs(5),
        socket.read_to_end(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(response.starts_with(b"HTTP/1.1 408"));
    assert!(requests.lock().unwrap().is_empty());
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

#[tokio::test]
async fn responses_preserves_reasoning_and_keeps_sessions_independent() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests.clone()).await;
    let (base, stop, server) = gateway(Provider::Responses, &upstream).await;
    let client = reqwest::Client::new();
    let raw = r#"{"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"password=FixturePass418"}]},{"type":"reasoning","encrypted_content":"[PASSWORD_1]","summary":[]},{"type":"function_call","name":"exec","arguments":"{\"[PASSWORD_1]\":\"Use FixturePass418\"}"}]}"#;
    for (session, body) in [("first", raw), ("second", r#"{"input":"hello"}"#)] {
        let response = client
            .post(format!("{base}/responses"))
            .header("session-id", session)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let output = response.text().await.unwrap();
        assert_eq!(output.contains("FixturePass418"), session == "first");
    }
    assert_eq!(
        requests.lock().unwrap()[0],
        raw.replace("FixturePass418", "[PASSWORD_1]")
    );
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

#[tokio::test]
async fn responses_replays_search_and_refusal_and_reserves_literals_before_tokenizing() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests.clone()).await;
    let (base, stop, server) = gateway(Provider::Responses, &upstream).await;
    let raw = json!({"input":[
        {"type":"message","role":"user","content":[{"type":"input_text","text":"password=FixturePass418"}]},
        {"type":"web_search_call","id":"ws_fixture","status":"completed","action":{
            "type":"search","query":"Find FixturePass418","queries":["FixturePass418"],
            "sources":[{"type":"url","url":"https://example.test/FixturePass418"}]
        }},
        {"type":"web_search_call","id":"ws_pending","status":"in_progress","action":null},
        {"type":"web_search_call","id":"ws_minimal","status":"completed","action":{"type":"search","queries":null,"sources":null}},
        {"type":"web_search_call","id":"ws_find","status":"completed","action":{
            "type":"find_in_page","pattern":"FixturePass418","url":"https://example.test/open/FixturePass418"
        }},
        {"type":"web_search_call","id":"ws_open","status":"completed","action":{"type":"open_page","url":null}},
        {"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"I cannot use FixturePass418"}]},
        {"type":"function_call","name":"fixture","arguments":r#"{"nested":["\u005bPASSWORD_1]"]}"#}
    ]}).to_string();
    let response = reqwest::Client::new()
        .post(format!("{base}/responses"))
        .header("session-id", "replay")
        .body(raw.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.text().await.unwrap().contains("[PASSWORD_1]"));
    let expected = raw.replace("FixturePass418", "[PASSWORD_2]");
    assert_eq!(*requests.lock().unwrap(), [expected]);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

#[tokio::test]
async fn responses_tokenizes_subagent_text_and_preserves_opaque_content() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (upstream, mock) = mock(requests.clone()).await;
    let (base, stop, server) = gateway(Provider::Responses, &upstream).await;
    let raw = r#"{"input":[{"type":"agent_message","id":"amsg_fixture","author":"agent-one","recipient":"agent-two","content":[{"type":"input_text","text":"password=FixturePass418"},{"type":"encrypted_content","encrypted_content":"sealed\u0020password=OpaqueFixture841"}],"internal_chat_message_metadata_passthrough":{"turn_id":"turn_fixture","content_item_metadata":[{"provenance":{"type":"tool","namespace":"fixture"}}]}}]}"#;
    let client = reqwest::Client::new();
    let submit = |body: String| {
        client
            .post(format!("{base}/responses"))
            .header("session-id", "subagent-fixture")
            .body(body)
    };
    let response = submit(raw.to_owned()).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.text().await.unwrap().contains("FixturePass418"));

    let invalid = raw.replace(
        "\"type\":\"encrypted_content\"",
        "\"type\":\"unknown_part\"",
    );
    let response = submit(invalid).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        *requests.lock().unwrap(),
        [raw.replace("FixturePass418", "[PASSWORD_1]")]
    );
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    mock.abort();
}

pub(super) async fn gateway(
    provider: Provider,
    upstream: &str,
) -> (
    String,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    start_gateway(provider, upstream, SessionMode::Header).await
}

async fn start_gateway(
    provider: Provider,
    upstream: &str,
    mode: SessionMode,
) -> (
    String,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let proxy = Proxy::new(provider, upstream, Registry::new(None, mode).unwrap()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = proxy.base_url(&listener).unwrap();
    let (stop, shutdown) = oneshot::channel();
    (url, stop, tokio::spawn(proxy.serve(listener, shutdown)))
}

pub(super) async fn mock(
    requests: Arc<Mutex<Vec<String>>>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let requests = requests.clone();
            tokio::spawn(async move {
                let service = hyper::service::service_fn(|request: Request<Incoming>| async {
                    let (parts, body) = request.into_parts();
                    let body = body.collect().await.unwrap().to_bytes();
                    requests
                        .lock()
                        .unwrap()
                        .push(std::str::from_utf8(&body).unwrap().to_owned());
                    if parts.uri.query() == Some("redirect=1") {
                        return Ok::<_, Infallible>(
                            Response::builder()
                                .status(307)
                                .header("location", "http://127.0.0.1:9/outside")
                                .body(Full::new(Bytes::new()))
                                .unwrap(),
                        );
                    }
                    let response = if parts.uri.path() == "/responses" {
                        json!({"output":[{"type":"message","content":[{"type":"output_text","text":"[PASSWORD_1]"}]}]})
                    } else {
                        json!({"content":[{"type":"text","text":"[PASSWORD_1]"}]})
                    };
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(response.to_string()))))
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), service)
                    .await;
            });
        }
    });
    (authority, server)
}

#[test]
fn gateway_output_excludes_fixture_values() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::proxy::messages_route_splices_history_and_rejects_bad_requests",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr)
            .matches("Claude attachment detected")
            .count(),
        1
    );
    for channel in [output.stdout, output.stderr] {
        assert!(!String::from_utf8_lossy(&channel).contains("FixtureAttachment"));
        assert!(!String::from_utf8_lossy(&channel).contains("FixturePass418"));
    }
}
