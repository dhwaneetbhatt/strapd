use std::{convert::Infallible, io, sync::Arc, time::Duration};

use bytes::{Bytes, BytesMut};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Frame, Incoming},
    header::{self, HeaderMap},
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::json;
use strapd_core::sanitize::VaultView;
use tokio::{net::TcpListener, task::JoinSet};

use crate::{protocol::Provider, registry::Registry, response};

type Body = UnsyncBoxBody<Bytes, io::Error>;
type Error = (StatusCode, &'static str);
const MAX_BODY: usize = 32 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 64;
pub(super) const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const REQUEST_BODY_TIMEOUT: Duration = Duration::from_secs(15);

pub struct Proxy {
    prefix: String,
    upstream: reqwest::Url,
    client: reqwest::Client,
    provider: Provider,
    registry: Registry,
}

impl Proxy {
    pub fn new(
        provider: Provider,
        upstream: &str,
        registry: Registry,
    ) -> Result<Self, &'static str> {
        let upstream = reqwest::Url::parse(upstream).map_err(|_| "invalid upstream URL")?;
        if !matches!(upstream.scheme(), "http" | "https")
            || upstream.host().is_none()
            || !upstream.username().is_empty()
            || upstream.password().is_some()
            || upstream.query().is_some()
            || upstream.fragment().is_some()
        {
            return Err("invalid upstream URL");
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| "entropy unavailable")?;
        let prefix = format!(
            "/{}",
            random
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(300))
            .build()
            .map_err(|_| "upstream client unavailable")?;
        Ok(Self {
            prefix,
            upstream,
            client,
            provider,
            registry,
        })
    }

    pub fn base_url(&self, listener: &TcpListener) -> io::Result<String> {
        Ok(format!("http://{}{}", listener.local_addr()?, self.prefix))
    }

    pub async fn serve(
        self,
        listener: TcpListener,
        stop: tokio::sync::oneshot::Receiver<()>,
    ) -> io::Result<()> {
        self.serve_with_capacity(listener, stop, MAX_CONNECTIONS)
            .await
    }

    pub(super) async fn serve_with_capacity(
        self,
        listener: TcpListener,
        stop: tokio::sync::oneshot::Receiver<()>,
        capacity: usize,
    ) -> io::Result<()> {
        if !listener.local_addr()?.ip().is_loopback() {
            return Err(io::Error::other("gateway listener must be loopback"));
        }
        let proxy = Arc::new(self);
        tokio::pin!(stop);
        let mut connections = JoinSet::new();
        let mut prune = tokio::time::interval(Duration::from_secs(3600));
        prune.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = &mut stop => break,
                _ = prune.tick() => {
                    if proxy.registry.prune().is_err() {
                        eprintln!("strapd-gateway: session pruning failed");
                    }
                }
                next = listener.accept() => {
                    let socket = match next {
                        Ok((socket, _)) => socket,
                        Err(error) if matches!(error.raw_os_error(), Some(libc::EBADF | libc::EINVAL | libc::ENOTSOCK)) => {
                            return Err(error);
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    };
                    if connections.len() == capacity {
                        while connections.try_join_next().is_some() {}
                        if connections.len() == capacity {
                            continue;
                        }
                    }
                    let proxy = proxy.clone();
                    connections.spawn(async move {
                        let service = hyper::service::service_fn(|request| async {
                            let response = proxy.forward(request).await
                                .unwrap_or_else(|(status, message)| proxy.error(status, message));
                            Ok::<_, Infallible>(response)
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(HEADER_TIMEOUT)
                            .serve_connection(TokioIo::new(socket), service).await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
        connections.shutdown().await;
        Arc::into_inner(proxy)
            .ok_or_else(|| io::Error::other("gateway connections did not shut down"))?
            .registry
            .shutdown()
            .map_err(io::Error::other)
    }

    async fn forward(&self, incoming: Request<Incoming>) -> Result<Response<Body>, Error> {
        let (parts, incoming) = incoming.into_parts();
        let path = parts
            .uri
            .path()
            .strip_prefix(&self.prefix)
            .filter(|path| path.starts_with('/'))
            .ok_or((StatusCode::NOT_FOUND, "unknown route"))?;
        let (post, restore) = route(self.provider, &parts.method, path)?;
        if parts.headers.contains_key(header::UPGRADE) {
            return Err((
                StatusCode::BAD_REQUEST,
                "HTTP stream upgrade is unsupported",
            ));
        }
        if encoded(&parts.headers) {
            return Err((
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported request encoding",
            ));
        }

        let body = tokio::time::timeout(
            REQUEST_BODY_TIMEOUT,
            Limited::new(incoming, MAX_BODY).collect(),
        )
        .await
        .map_err(|_| (StatusCode::REQUEST_TIMEOUT, "request body timed out"))?
        .map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                "request body unavailable or too large",
            )
        })?
        .to_bytes();
        let (body, snapshot) = if post {
            let input = std::str::from_utf8(&body)
                .map_err(|_| (StatusCode::BAD_REQUEST, "invalid request UTF-8"))?;
            let header = match self.provider {
                Provider::Anthropic => "x-claude-code-session-id",
                Provider::Responses => "session-id",
            };
            let id = parts
                .headers
                .get(header)
                .map(|value| {
                    value
                        .to_str()
                        .ok()
                        .filter(|id| !id.is_empty() && id.len() <= 256)
                        .ok_or((StatusCode::BAD_REQUEST, "invalid session identifier"))
                })
                .transpose()?;
            if parts.headers.get_all(header).iter().count() > 1 {
                return Err((StatusCode::BAD_REQUEST, "duplicate session identifier"));
            }
            let result = self
                .registry
                .redact(id, self.provider, input)
                .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
            (
                match result.body {
                    std::borrow::Cow::Borrowed(_) => body.clone(),
                    std::borrow::Cow::Owned(output) => Bytes::from(output),
                },
                result.vault,
            )
        } else {
            if !body.is_empty() {
                return Err((StatusCode::BAD_REQUEST, "GET request has a body"));
            }
            (body, Vec::new())
        };

        let suffix = parts
            .uri
            .path_and_query()
            .map_or(path, |route| &route.as_str()[self.prefix.len()..]);
        let base_path = self.upstream.path().trim_end_matches('/');
        let suffix = suffix
            .strip_prefix(base_path)
            .filter(|part| part.starts_with('/'))
            .unwrap_or(suffix);
        let url = format!("{}{suffix}", self.upstream.as_str().trim_end_matches('/'));
        let mut headers = filtered_headers(&parts.headers);
        headers.remove(header::HOST);
        headers.insert(
            header::ACCEPT_ENCODING,
            header::HeaderValue::from_static("identity"),
        );
        let wants_stream = headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(',')
                    .any(|mime| mime.trim() == "text/event-stream")
            });
        let mut upstream = self
            .client
            .request(parts.method, url)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "upstream request failed"))?;
        let status = upstream.status();
        if status.is_redirection() && status != StatusCode::NOT_MODIFIED {
            return Err((StatusCode::BAD_GATEWAY, "upstream redirect refused"));
        }
        if encoded(upstream.headers()) {
            return Err((StatusCode::BAD_GATEWAY, "unsupported upstream encoding"));
        }
        if status.is_client_error() || status.is_server_error() {
            eprintln!("strapd-gateway: upstream HTTP {}", status.as_u16());
        }
        let mut headers = filtered_headers(upstream.headers());
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok());
        let untyped =
            self.provider == Provider::Responses && wants_stream && content_type.is_none();
        let stream =
            content_type.is_some_and(|value| value.starts_with("text/event-stream")) || untyped;
        let body = if restore && status.is_success() && stream {
            if untyped {
                headers.insert(
                    header::CONTENT_TYPE,
                    header::HeaderValue::from_static("text/event-stream"),
                );
            }
            stream_response(upstream, snapshot, self.provider)
        } else {
            let mut bytes = BytesMut::new();
            while let Some(chunk) = upstream
                .chunk()
                .await
                .map_err(|_| (StatusCode::BAD_GATEWAY, "upstream response failed"))?
            {
                if bytes.len() + chunk.len() > MAX_BODY {
                    return Err((StatusCode::BAD_GATEWAY, "upstream response too large"));
                }
                bytes.extend_from_slice(&chunk);
            }
            if restore && status.is_success() {
                let view = VaultView::new(&snapshot)
                    .map_err(|_| (StatusCode::BAD_GATEWAY, "vault snapshot unavailable"))?;
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| (StatusCode::BAD_GATEWAY, "invalid upstream UTF-8"))?;
                match response::restore_body(self.provider, text, &view)
                    .map_err(|message| (StatusCode::BAD_GATEWAY, message))?
                {
                    std::borrow::Cow::Borrowed(_) => full(bytes.freeze()),
                    std::borrow::Cow::Owned(output) => full(output),
                }
            } else {
                full(bytes.freeze())
            }
        };
        let mut response = Response::new(body);
        *response.headers_mut() = headers;
        *response.status_mut() = status;
        Ok(response)
    }

    fn error(&self, status: StatusCode, message: &'static str) -> Response<Body> {
        eprintln!("strapd-gateway: HTTP {} {message}", status.as_u16());
        let error = json!({"type":"invalid_request_error","message":message});
        let body = match self.provider {
            Provider::Anthropic => json!({"type":"error","error":error}),
            Provider::Responses => json!({"error":error}),
        };
        let mut response = Response::new(full(body.to_string()));
        *response.status_mut() = status;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        response.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
        response
    }
}

fn route(provider: Provider, method: &Method, path: &str) -> Result<(bool, bool), Error> {
    match (provider, method, path) {
        (_, &Method::GET, _) => Ok((false, false)),
        (Provider::Anthropic, &Method::POST, "/v1/messages") => Ok((true, true)),
        (Provider::Anthropic, &Method::POST, "/v1/messages/count_tokens") => Ok((true, false)),
        (
            Provider::Responses,
            &Method::POST,
            "/responses" | "/v1/responses" | "/backend-api/codex/responses",
        ) => Ok((true, true)),
        _ => Err((StatusCode::BAD_REQUEST, "endpoint has no tokenization rule")),
    }
}

fn encoded(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|value| value != "identity")
}

fn filtered_headers(source: &HeaderMap) -> HeaderMap {
    let mut headers = source.clone();
    for name in source
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
    {
        headers.remove(name.trim());
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "content-length",
    ] {
        headers.remove(name);
    }
    headers
}

fn full(body: impl Into<Bytes>) -> Body {
    Full::new(body.into())
        .map_err(|never| match never {})
        .boxed_unsync()
}

fn stream_response(mut upstream: reqwest::Response, snapshot: Vec<u8>, provider: Provider) -> Body {
    let stream = async_stream::try_stream! {
        let view = VaultView::new(&snapshot).map_err(|_| io::Error::other("vault snapshot unavailable"))?;
        let mut restore = response::Stream::new(provider);
        let mut buffer = BytesMut::new();
        while let Some(chunk) = upstream.chunk().await.map_err(|_| io::Error::other("upstream stream failed"))? {
            let mut remaining = chunk.as_ref();
            while !remaining.is_empty() {
                let available = (MAX_BODY - buffer.len()).min(remaining.len());
                if available == 0 {
                    Err(io::Error::other("upstream event too large"))?;
                }
                let (part, rest) = remaining.split_at(available);
                buffer.extend_from_slice(part);
                remaining = rest;
                while let Some(end) = response::frame_end(&buffer) {
                    let frame = buffer.split_to(end).freeze();
                    let text = std::str::from_utf8(&frame).map_err(|_| io::Error::other("invalid upstream UTF-8"))?;
                    let output = restore.event(text, &view).map_err(io::Error::other)?;
                    yield Frame::data(match output {
                        std::borrow::Cow::Borrowed(_) => frame,
                        std::borrow::Cow::Owned(output) => Bytes::from(output),
                    });
                }
            }
        }
        if !buffer.is_empty() {
            Err(io::Error::other("incomplete upstream event"))?;
        }
    };
    StreamBody::new(stream)
        .map_err(|error: io::Error| {
            eprintln!("strapd-gateway: {error}");
            error
        })
        .boxed_unsync()
}
