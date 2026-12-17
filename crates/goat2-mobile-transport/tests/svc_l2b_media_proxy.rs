//! Native player requests use raw HTTP so missing/duplicate Host fields and
//! players that never read are observable at the loopback boundary.
use futures_util::stream;
use goat2_mobile_transport::svc::{
    BoxFuture, Cancel,
    http_pool::{PoolError, PoolTarget},
    media_proxy::{
        MediaProxy, MediaProxyConfig, MediaProxyError, MediaUpstream, UpstreamRequest,
        UpstreamResponse,
    },
    owner_gen::OwnerRegistry,
};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{
    HeaderMap, StatusCode,
    body::{Bytes, Frame},
    header,
};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use zeroize::Zeroizing;

fn target() -> PoolTarget {
    PoolTarget {
        phone_key: "phone".into(),
        node_id: "node".into(),
        node_noise_pub: "pub".into(),
        service: "goat2".into(),
    }
}

#[derive(Default)]
struct Upstream {
    calls: AtomicUsize,
    ranges: Mutex<HeaderMap>,
    release: Cancel,
    streams: Mutex<Vec<Cancel>>,
    producing: Arc<AtomicUsize>,
}

impl MediaUpstream for Upstream {
    fn fetch(
        &self,
        req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.streams.lock().unwrap().push(req.cancel);
        let mut ranges = HeaderMap::new();
        if let Some(v) = req.range {
            ranges.insert(header::RANGE, v);
        }
        if let Some(v) = req.if_range {
            ranges.insert(header::IF_RANGE, v);
        }
        *self.ranges.lock().unwrap() = ranges;
        let release = self.release.clone();
        let producing = self.producing.clone();
        Box::pin(async move {
            let mut headers = HeaderMap::new();
            let mut status = StatusCode::OK;
            let body = match req.path.as_str() {
                "/range" => {
                    status = StatusCode::PARTIAL_CONTENT;
                    for (name, value) in [
                        (header::CONTENT_RANGE, "bytes 10-19/100"),
                        (header::ACCEPT_RANGES, "bytes"),
                        (header::CONTENT_TYPE, "video/mp4"),
                        (header::CONTENT_LENGTH, "10"),
                        (header::ETAG, "\"one\""),
                        (header::SET_COOKIE, "private=1"),
                        (header::LOCATION, "/private"),
                    ] {
                        headers.insert(name, value.parse().unwrap());
                    }
                    let chunks = stream::unfold((0, release), |(i, release)| async move {
                        let bytes = match i {
                            0 => "first",
                            1 => {
                                release.canceled().await;
                                "last!"
                            }
                            _ => return None,
                        };
                        Some((
                            Ok::<_, io::Error>(Frame::data(Bytes::from_static(bytes.as_bytes()))),
                            (i + 1, release),
                        ))
                    });
                    StreamBody::new(chunks).boxed_unsync()
                }
                "/endless" => {
                    let chunk = Bytes::from(vec![0; 64 * 1024]);
                    let chunks = stream::unfold(
                        (true, chunk, producing),
                        |(first, chunk, count)| async move {
                            if first {
                                count.fetch_add(1, Ordering::SeqCst);
                            }
                            Some((
                                Ok::<_, io::Error>(Frame::data(chunk.clone())),
                                (false, chunk, count),
                            ))
                        },
                    );
                    StreamBody::new(chunks).boxed_unsync()
                }
                "/self" => Full::new(Bytes::from_static(b"self"))
                    .map_err(|never| match never {})
                    .boxed_unsync(),
                _ => panic!("unexpected upstream path"),
            };
            Ok(UpstreamResponse {
                status,
                headers,
                body,
            })
        })
    }
}

struct Fixture {
    proxy: MediaProxy,
    owners: Arc<OwnerRegistry>,
    upstream: Arc<Upstream>,
}

impl Fixture {
    async fn new() -> Self {
        let owners = OwnerRegistry::new();
        let upstream = Arc::new(Upstream::default());
        let proxy = MediaProxy::start(
            upstream.clone(),
            owners.clone(),
            MediaProxyConfig::default(),
        )
        .await
        .unwrap();
        Self {
            proxy,
            owners,
            upstream,
        }
    }

    fn route(&self, path: &str, owned: bool) -> Zeroizing<String> {
        let owner = owned.then(|| ("account", self.owners.generation("account")));
        self.proxy.register_route(target(), path, owner).unwrap()
    }

    fn host(&self) -> String {
        format!("Host: 127.0.0.1:{}\r\n", self.proxy.port())
    }

    async fn send(&self, method: &str, url: &str, headers: &str) -> TcpStream {
        let path = url.strip_prefix(&self.proxy.base_url()).unwrap();
        let mut socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, self.proxy.port()))
            .await
            .unwrap();
        let request = Zeroizing::new(format!(
            "{method} {path} HTTP/1.1\r\n{headers}Connection: close\r\n\r\n"
        ));
        socket.write_all(request.as_bytes()).await.unwrap();
        socket
    }

    async fn get(&self, url: &str, extra: &str) -> TcpStream {
        self.send("GET", url, &format!("{}{extra}", self.host()))
            .await
    }

    async fn rejected(&self, method: &str, url: &str, headers: &str, expected: u16) {
        let (status, fields, _) = response(self.send(method, url, headers).await).await;
        assert_eq!(status, expected);
        if expected == 405 {
            assert_eq!(fields[header::ALLOW], "GET, HEAD");
        }
        assert_eq!(self.proxy.upstream_calls(), 0);
        assert_eq!(self.upstream.calls.load(Ordering::SeqCst), 0);
    }
}

async fn bounded<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(5), f)
        .await
        .expect("loopback progress")
}

async fn until(mut ready: impl FnMut() -> bool) {
    bounded(async {
        while !ready() {
            tokio::task::yield_now().await;
        }
    })
    .await
}

async fn response(socket: TcpStream) -> (u16, HeaderMap, BufReader<TcpStream>) {
    bounded(async {
        let mut reader = BufReader::new(socket);
        let mut fields = HeaderMap::new();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let status = line
            .split_ascii_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            fields.append(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.trim().parse().unwrap(),
            );
        }
        (status, fields, reader)
    })
    .await
}

fn credentials(url: &str) -> (&str, &str) {
    let mut pieces = url.split_once("/m/").unwrap().1.split('/');
    let token = pieces.next().unwrap();
    let id = pieces.next().unwrap();
    assert_eq!((token.len(), id.len()), (43, 22));
    (token, id)
}

fn corrupt(url: &str, part: &str) -> Zeroizing<String> {
    let replacement = if part.starts_with('a') { "b" } else { "a" };
    Zeroizing::new(url.replacen(part, &format!("{replacement}{}", &part[1..]), 1))
}

#[tokio::test]
async fn rejects_invalid_capabilities_hosts_methods_and_ranges_before_upstream() {
    let s = Fixture::new().await;
    let route = s.route("/self", true);
    let (token, id) = credentials(&route);
    let host = s.host();
    s.rejected("GET", &corrupt(&route, token), &host, 403).await;
    s.rejected("GET", &route, "Host: localhost\r\n", 403).await;
    s.rejected("GET", &route, "", 403).await;
    s.rejected("GET", &route, &host.repeat(2), 403).await;
    s.rejected("POST", &route, &host, 405).await;
    s.rejected("GET", &corrupt(&route, id), &host, 404).await;
    for range in ["items=1-3", "bytes=bad", "bytes=1-3\r\nRange: bytes=2-4"] {
        s.rejected("GET", &route, &format!("{host}Range: {range}\r\n"), 400)
            .await;
    }
    s.owners.commit_retirement("account");
    s.rejected("GET", &route, &host, 410).await;
}

#[tokio::test]
async fn malformed_byte_range_without_a_dash_never_reaches_upstream() {
    let s = Fixture::new().await;
    let route = s.route("/self", false);
    s.rejected(
        "GET",
        &route,
        &format!("{}Range: bytes=10\r\n", s.host()),
        400,
    )
    .await;
}

#[tokio::test]
async fn proxy_debug_and_registration_errors_redact_both_capabilities() {
    let s = Fixture::new().await;
    let route = s.route("/self", true);
    let (token, id) = credentials(&route);
    let check = |text: String| {
        assert!(!text.contains(token), "token exposed");
        assert!(!text.contains(id), "route id exposed");
    };
    check(format!("{:?}", s.proxy));
    // Discard even an unexpected success URL before an assertion can format it.
    let invalid = s
        .proxy
        .register_route(target(), &route, None)
        .map(drop)
        .unwrap_err();
    assert!(matches!(invalid, MediaProxyError::Invalid(_)));
    check(invalid.to_string());
    let stale = s.owners.generation("account");
    s.owners.commit_retirement("account");
    let retired = s
        .proxy
        .register_route(target(), "/self", Some(("account", stale)))
        .map(drop)
        .unwrap_err();
    assert!(matches!(retired, MediaProxyError::Retired));
    check(retired.to_string());
    s.proxy.shutdown();
    let closed = s
        .proxy
        .register_route(target(), "/self", None)
        .map(drop)
        .unwrap_err();
    assert!(matches!(closed, MediaProxyError::Closed));
    check(closed.to_string());
}

async fn first_chunk(s: &Fixture, route: &str) -> BufReader<TcpStream> {
    let socket = s
        .get(route, "Range: bytes=10-19\r\nIf-Range: \"one\"\r\n")
        .await;
    let (status, headers, mut reader) = response(socket).await;
    assert_eq!(status, 206);
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 10-19/100");
    assert_eq!(headers[header::CONTENT_LENGTH], "10");
    assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    assert_eq!(headers[header::ETAG], "\"one\"");
    assert!(!headers.contains_key(header::SET_COOKIE));
    assert!(!headers.contains_key(header::LOCATION));
    let mut buf = [0; 5];
    bounded(reader.read_exact(&mut buf)).await.unwrap();
    assert_eq!(&buf, b"first");
    reader
}

#[tokio::test]
async fn range_and_if_range_forwarded_with_only_allowlisted_response_fields_and_live_body() {
    let s = Fixture::new().await;
    let route = s.route("/range", false);
    let mut player = first_chunk(&s, &route).await;
    assert_eq!(s.proxy.upstream_calls(), 1);
    assert_eq!(s.upstream.calls.load(Ordering::SeqCst), 1);
    {
        let forwarded = s.upstream.ranges.lock().unwrap();
        assert_eq!(forwarded[header::RANGE], "bytes=10-19");
        assert_eq!(forwarded[header::IF_RANGE], "\"one\"");
    }
    assert_eq!(s.proxy.active_streams(), 1);
    s.upstream.release.cancel();
    let mut rest = Vec::new();
    bounded(player.read_to_end(&mut rest)).await.unwrap();
    assert_eq!(rest, b"last!");
    assert_eq!(s.proxy.active_streams(), 0);
}

/// Go owner_retire_test.go, TestRetireFreesTheSlotsOfPlayersThatStopReading.
#[tokio::test]
async fn retiring_non_reading_players_frees_both_slots_for_untagged_playback() {
    let s = Fixture::new().await;
    let owned = s.route("/endless", true);
    let untagged = s.route("/self", false);
    let players = [s.get(&owned, "").await, s.get(&owned, "").await];
    until(|| s.proxy.active_streams() == 2 && s.upstream.producing.load(Ordering::SeqCst) == 2)
        .await;
    assert_eq!(s.proxy.upstream_calls(), 2);
    let next = s.owners.commit_retirement("account");
    s.owners.sweep("account", next);
    timeout(Duration::from_secs(3), async {
        let (status, _, mut player) = response(s.get(&untagged, "").await).await;
        assert_eq!(status, 200);
        let mut body = Vec::new();
        player.read_to_end(&mut body).await.unwrap();
        assert_eq!(body, b"self");
        until(|| s.proxy.active_streams() == 0).await;
    })
    .await
    .expect("retired players blocked untagged playback");
    assert_eq!(s.upstream.calls.load(Ordering::SeqCst), 3);
    assert!(
        s.upstream.streams.lock().unwrap()[..2]
            .iter()
            .all(Cancel::is_canceled)
    );
    drop(players);
}

#[tokio::test]
async fn unregister_cancels_just_its_player_and_shutdown_cancels_the_rest() {
    let s = Fixture::new().await;
    let owned = s.route("/range", true);
    let untagged = s.route("/range", false);
    let mut a = first_chunk(&s, &owned).await;
    let mut b = first_chunk(&s, &untagged).await;
    assert_eq!(s.proxy.active_streams(), 2);
    s.proxy.unregister_route(&owned);
    assert_eq!(bounded(a.read(&mut [0])).await.unwrap(), 0);
    until(|| s.proxy.active_streams() == 1).await;
    assert_eq!(s.proxy.route_count(), 1);
    {
        let streams = s.upstream.streams.lock().unwrap();
        assert!(streams[0].is_canceled());
        assert!(!streams[1].is_canceled());
    }
    s.proxy.shutdown();
    assert_eq!(bounded(b.read(&mut [0])).await.unwrap(), 0);
    until(|| s.proxy.active_streams() == 0).await;
    assert!(s.upstream.streams.lock().unwrap()[1].is_canceled());
    assert_eq!(s.proxy.route_count(), 0);
}
