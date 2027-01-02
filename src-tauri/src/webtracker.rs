//! Archipelago WebHost tracker API client and room page helper.
//!
//! Endpoints and field names follow `WebHostLib/api/room.py` (`/api/room_status/<room>`:
//! `tracker`, `last_port`) and `WebHostLib/api/tracker.py` (`/api/static_tracker/<tracker>`:
//! `player_locations_total[{team, player, total_locations}]`; `/api/tracker/<tracker>`:
//! `player_checks_done[{team, player, locations}]`) on Archipelago `main`.
//!
//! reqwest 0.13 with `rustls-no-provider` builds its TLS config from the process-default rustls
//! provider and panics if none is installed, so the shared client installs it first: `ring`, the
//! same provider tokio-tungstenite picks from rustls crate features (see `ap::net`).
//!
//! Only `https://` URLs are accepted. Test builds also accept `http://` to a loopback host, so
//! tests can reach an in-process mock server.

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};

const TIMEOUT: Duration = Duration::from_secs(10);
/// Larger response bodies are `Unreachable`.
const MAX_BODY: usize = 4 << 20;

/// A room's WebHost tracker. Stored in `rooms.json`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WebTracker {
    /// Origin of the WebHost, e.g. `https://archipelago.gg`.
    pub base: String,
    /// The room id, when known, so the port can be refreshed later.
    pub room_id: Option<String>,
    pub tracker_id: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct RoomPage {
    pub web_tracker: WebTracker,
    /// `<host>:<last_port>`, when the room page reports a port.
    pub server: Option<String>,
}

/// Serialised as a plain string.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub enum WebTrackerError {
    /// Not an `https://<host>/room/<id>` or `/tracker/<id>` URL. No request was made.
    InvalidUrl,
    /// The WebHost answered 404.
    NotFound,
    /// Connection error, timeout, any other non-success status, or an unexpected body.
    Unreachable,
}

use WebTrackerError::{InvalidUrl, NotFound, Unreachable};

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    // Err only means a provider is already installed (ring too: it is the only one compiled in).
    // ponytail: rustls 0.23.48 deprecated ring's provider (no post-quantum kx); revisit when the
    // workspace moves off ring.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent(concat!("amethyst/", env!("CARGO_PKG_VERSION")))
        .https_only(!cfg!(test))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .expect("reqwest client")
});

pub async fn resolve_room_page(url: &str) -> Result<RoomPage, WebTrackerError> {
    resolve_room_page_with(url, TIMEOUT).await
}

/// Opens the page of `t`'s room, as its players do to start it. It needs `room_id`.
pub async fn open_room_page(t: &WebTracker) -> Result<(), WebTrackerError> {
    let id = t.room_id.as_deref().filter(|id| valid_id(id));
    let url = format!("{}/room/{}", t.base, id.ok_or(InvalidUrl)?);
    let resp = CLIENT.get(url).timeout(TIMEOUT).send().await;
    match resp.map_err(|_| Unreachable)?.status() {
        StatusCode::NOT_FOUND => Err(NotFound),
        s if !s.is_success() => Err(Unreachable),
        _ => Ok(()),
    }
}

pub async fn fetch_totals(t: &WebTracker) -> Result<BTreeMap<(i64, i64), usize>, WebTrackerError> {
    fetch_totals_with(t, TIMEOUT).await
}

pub async fn fetch_checked(t: &WebTracker) -> Result<BTreeMap<(i64, i64), usize>, WebTrackerError> {
    fetch_checked_with(t, TIMEOUT).await
}

async fn resolve_room_page_with(url: &str, timeout: Duration) -> Result<RoomPage, WebTrackerError> {
    let url = Url::parse(url).map_err(|_| InvalidUrl)?;
    let base = origin(&url).ok_or(InvalidUrl)?;
    let host = url.host_str().ok_or(InvalidUrl)?;
    let segs: Vec<&str> = url
        .path_segments()
        .ok_or(InvalidUrl)?
        .filter(|s| !s.is_empty())
        .collect();
    match segs[..] {
        ["tracker", id] if valid_id(id) => Ok(RoomPage {
            web_tracker: WebTracker {
                base,
                room_id: None,
                tracker_id: id.to_owned(),
            },
            server: None,
        }),
        ["room", id] if valid_id(id) => {
            #[derive(Deserialize)]
            struct RoomStatus {
                tracker: String,
                #[serde(default)]
                last_port: Option<i64>,
            }
            let status: RoomStatus =
                get_json(&format!("{base}/api/room_status/{id}"), timeout).await?;
            if !valid_id(&status.tracker) {
                return Err(Unreachable);
            }
            let server = status
                .last_port
                .filter(|p| *p > 0)
                .map(|p| format!("{host}:{p}"));
            Ok(RoomPage {
                web_tracker: WebTracker {
                    base,
                    room_id: Some(id.to_owned()),
                    tracker_id: status.tracker,
                },
                server,
            })
        }
        _ => Err(InvalidUrl),
    }
}

async fn fetch_totals_with(
    t: &WebTracker,
    timeout: Duration,
) -> Result<BTreeMap<(i64, i64), usize>, WebTrackerError> {
    #[derive(Deserialize)]
    struct Body {
        player_locations_total: Vec<Total>,
    }
    #[derive(Deserialize)]
    struct Total {
        team: i64,
        player: i64,
        total_locations: usize,
    }
    let body: Body = get_json(&api_url(t, "static_tracker")?, timeout).await?;
    Ok(body
        .player_locations_total
        .into_iter()
        .map(|r| ((r.team, r.player), r.total_locations))
        .collect())
}

async fn fetch_checked_with(
    t: &WebTracker,
    timeout: Duration,
) -> Result<BTreeMap<(i64, i64), usize>, WebTrackerError> {
    #[derive(Deserialize)]
    struct Body {
        player_checks_done: Vec<Done>,
    }
    #[derive(Deserialize)]
    struct Done {
        team: i64,
        player: i64,
        locations: Vec<IgnoredAny>,
    }
    let body: Body = get_json(&api_url(t, "tracker")?, timeout).await?;
    Ok(body
        .player_checks_done
        .into_iter()
        .map(|r| ((r.team, r.player), r.locations.len()))
        .collect())
}

/// `base` comes from `rooms.json`, so it is checked again.
fn api_url(t: &WebTracker, endpoint: &str) -> Result<String, WebTrackerError> {
    let base = normalize_base(&t.base).ok_or(InvalidUrl)?;
    if !valid_id(&t.tracker_id) {
        return Err(InvalidUrl);
    }
    Ok(format!("{base}/api/{endpoint}/{}", t.tracker_id))
}

/// `base` as an origin (`https://host[:port]`), or `None` unless it is one: https, a host, no
/// userinfo, no path but `/`, no query or fragment.
pub fn normalize_base(base: &str) -> Option<String> {
    let url = Url::parse(base).ok()?;
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    origin(&url)
}

/// The origin of an https URL with a host and no userinfo (test builds: or http to loopback).
fn origin(url: &Url) -> Option<String> {
    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" => cfg!(test) && url.host_str().is_some_and(is_loopback),
        _ => false,
    };
    let ok = scheme_ok
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty()
        && url.password().is_none();
    ok.then(|| url.origin().ascii_serialization())
}

async fn get_json<T: DeserializeOwned>(url: &str, timeout: Duration) -> Result<T, WebTrackerError> {
    let mut resp = CLIENT
        .get(url)
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| Unreachable)?;
    match resp.status() {
        StatusCode::NOT_FOUND => return Err(NotFound),
        s if !s.is_success() => return Err(Unreachable),
        _ => {}
    }
    if resp.content_length().is_some_and(|n| n > MAX_BODY as u64) {
        return Err(Unreachable);
    }
    // The request timeout also covers reading the body.
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| Unreachable)? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(Unreachable);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Unreachable)
}

/// WebHost ids are short base64url UUIDs; anything else never goes into a request path.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "[::1]" | "localhost")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// In-process HTTP/1.1 mock on 127.0.0.1. Unknown paths get 404; `hang` accepts and never
    /// answers. Every request path is recorded; routes can change while it runs.
    pub(crate) struct Mock {
        pub(crate) base: String,
        seen: Arc<Mutex<Vec<String>>>,
        routes: Arc<Mutex<HashMap<String, String>>>,
    }

    /// A port that accepts and at once closes every connection. Unlike the port of a dropped
    /// listener, no parallel test's mock can bind it meanwhile.
    pub(crate) async fn closed_port() -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { while listener.accept().await.is_ok() {} });
        addr
    }

    pub(crate) async fn mock(routes: &[(&str, &str)], hang: bool) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let routes = Arc::new(Mutex::new(
            routes
                .iter()
                .map(|(p, b)| (p.to_string(), b.to_string()))
                .collect::<HashMap<_, _>>(),
        ));
        let (log, table) = (seen.clone(), routes.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf);
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                log.lock().unwrap().push(path.clone());
                if hang {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        drop(sock);
                    });
                    continue;
                }
                let (status, body) = match table.lock().unwrap().get(&path) {
                    Some(b) => ("200 OK", b.clone()),
                    None => ("404 NOT FOUND", "{}".to_owned()),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        Mock { base, seen, routes }
    }

    impl Mock {
        pub(crate) fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }

        /// `Some(body)` serves `path`, `None` makes it 404.
        pub(crate) fn route(&self, path: &str, body: Option<&str>) {
            let mut r = self.routes.lock().unwrap();
            match body {
                Some(b) => r.insert(path.to_owned(), b.to_owned()),
                None => r.remove(path),
            };
        }
    }

    const ROOM_STATUS: &str = r#"{
        "tracker": "FakeTracker_123",
        "players": [["Alice", "Fake Game"], ["Bob", "Other Game"]],
        "last_port": 38281,
        "timeout": 7200,
        "downloads": [{"slot": 1, "download": "/slot_file/x/1"}]
    }"#;

    #[tokio::test]
    async fn room_url_resolves_tracker_and_server() {
        let m = mock(&[("/api/room_status/FakeRoom-1", ROOM_STATUS)], false).await;
        let page = resolve_room_page_with(&format!("{}/room/FakeRoom-1/?x=1#top", m.base), TIMEOUT)
            .await
            .unwrap();
        assert_eq!(
            page,
            RoomPage {
                web_tracker: WebTracker {
                    base: m.base.clone(),
                    room_id: Some("FakeRoom-1".into()),
                    tracker_id: "FakeTracker_123".into(),
                },
                server: Some("127.0.0.1:38281".into()),
            }
        );
        assert_eq!(m.seen(), ["/api/room_status/FakeRoom-1"]);
    }

    #[tokio::test]
    async fn last_port_zero_gives_no_server() {
        let body = r#"{"tracker": "FakeTracker", "last_port": 0}"#;
        let m = mock(&[("/api/room_status/FakeRoom", body)], false).await;
        let page = resolve_room_page_with(&format!("{}/room/FakeRoom", m.base), TIMEOUT)
            .await
            .unwrap();
        assert_eq!(page.server, None);
        assert_eq!(page.web_tracker.tracker_id, "FakeTracker");
    }

    #[tokio::test]
    async fn tracker_url_makes_no_request() {
        let m = mock(&[], false).await;
        let page = resolve_room_page_with(&format!("{}/tracker/FakeTracker/", m.base), TIMEOUT)
            .await
            .unwrap();
        assert_eq!(
            page,
            RoomPage {
                web_tracker: WebTracker {
                    base: m.base.clone(),
                    room_id: None,
                    tracker_id: "FakeTracker".into()
                },
                server: None,
            }
        );
        assert!(m.seen().is_empty());
    }

    #[tokio::test]
    async fn missing_room_is_not_found() {
        let m = mock(&[], false).await;
        let r = resolve_room_page_with(&format!("{}/room/Nope", m.base), TIMEOUT).await;
        assert_eq!(r, Err(NotFound));
    }

    #[tokio::test]
    async fn closed_port_is_unreachable() {
        let addr = closed_port().await;
        let r = resolve_room_page_with(&format!("http://{addr}/room/FakeRoom"), TIMEOUT).await;
        assert_eq!(r, Err(Unreachable));
    }

    #[tokio::test]
    async fn bad_json_is_unreachable() {
        let m = mock(&[("/api/room_status/FakeRoom", "not json")], false).await;
        let r = resolve_room_page_with(&format!("{}/room/FakeRoom", m.base), TIMEOUT).await;
        assert_eq!(r, Err(Unreachable));
    }

    #[tokio::test]
    async fn invalid_urls_make_no_request() {
        let m = mock(&[("/api/room_status/FakeRoom", ROOM_STATUS)], false).await;
        let port = m.base.rsplit(':').next().unwrap().to_owned();
        for url in [
            "http://example.invalid/room/FakeRoom".to_owned(),
            format!("ftp://127.0.0.1:{port}/room/FakeRoom"),
            format!("{}/seed/FakeRoom", m.base),
            format!("{}/room/", m.base),
            format!("{}/room", m.base),
            format!("{}/room/FakeRoom/extra", m.base),
            format!("{}/room/..%2Fapi", m.base),
            format!("http://user:pw@127.0.0.1:{port}/room/FakeRoom"),
            "not a url".to_owned(),
            "https:///room/FakeRoom".to_owned(),
        ] {
            assert_eq!(
                resolve_room_page_with(&url, TIMEOUT).await,
                Err(InvalidUrl),
                "{url}"
            );
        }
        assert!(m.seen().is_empty());
    }

    #[tokio::test]
    async fn totals_and_checked_parse_by_team_and_slot() {
        let static_body = r#"{
            "groups": [],
            "datapackage": {"Fake Game": {"checksum": "abc"}},
            "player_locations_total": [
                {"team": 0, "player": 1, "total_locations": 120, "extra": true},
                {"team": 0, "player": 2, "total_locations": 45},
                {"team": 1, "player": 1, "total_locations": 7}
            ],
            "player_game": [{"team": 0, "player": 1, "game": "Fake Game"}]
        }"#;
        let live_body = r#"{
            "aliases": [{"team": 0, "player": 1, "alias": null}],
            "player_checks_done": [
                {"team": 0, "player": 1, "locations": [1001, 1002, 1003]},
                {"team": 0, "player": 2, "locations": []},
                {"team": 1, "player": 1, "locations": [5]}
            ],
            "total_checks_done": [{"team": 0, "checks_done": 3}],
            "player_status": [{"team": 0, "player": 1, "status": 30}]
        }"#;
        let m = mock(
            &[
                ("/api/static_tracker/FakeTracker", static_body),
                ("/api/tracker/FakeTracker", live_body),
            ],
            false,
        )
        .await;
        let t = WebTracker {
            base: m.base.clone(),
            room_id: None,
            tracker_id: "FakeTracker".into(),
        };
        let totals = fetch_totals(&t).await.unwrap();
        assert_eq!(
            totals,
            BTreeMap::from([((0, 1), 120), ((0, 2), 45), ((1, 1), 7)])
        );
        let checked = fetch_checked(&t).await.unwrap();
        assert_eq!(
            checked,
            BTreeMap::from([((0, 1), 3), ((0, 2), 0), ((1, 1), 1)])
        );
    }

    #[tokio::test]
    async fn fetch_rejects_bad_tracker_id_without_request() {
        let m = mock(&[], false).await;
        let t = WebTracker {
            base: m.base.clone(),
            room_id: None,
            tracker_id: "../x".into(),
        };
        assert_eq!(fetch_checked(&t).await, Err(InvalidUrl));
        assert!(m.seen().is_empty());
    }

    #[tokio::test]
    async fn timeout_is_enforced() {
        let m = mock(&[], true).await;
        let started = std::time::Instant::now();
        let r = resolve_room_page_with(
            &format!("{}/room/FakeRoom", m.base),
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(r, Err(Unreachable));
        assert!(started.elapsed() < Duration::from_secs(5));
        let t = WebTracker {
            base: m.base.clone(),
            room_id: None,
            tracker_id: "FakeTracker".into(),
        };
        assert_eq!(
            fetch_totals_with(&t, Duration::from_millis(300)).await,
            Err(Unreachable)
        );
        assert_eq!(
            fetch_checked_with(&t, Duration::from_millis(300)).await,
            Err(Unreachable)
        );
    }

    #[tokio::test]
    async fn oversized_body_is_unreachable() {
        let body = format!(
            r#"{{"tracker": "FakeTracker", "pad": "{}"}}"#,
            "a".repeat(MAX_BODY)
        );
        let m = mock(&[("/api/room_status/FakeRoom", &body)], false).await;
        let r = resolve_room_page_with(&format!("{}/room/FakeRoom", m.base), TIMEOUT).await;
        assert_eq!(r, Err(Unreachable));
    }

    #[test]
    fn base_must_be_an_https_origin() {
        let ok = |b| normalize_base(b);
        assert_eq!(
            ok("https://archipelago.gg"),
            Some("https://archipelago.gg".into())
        );
        assert_eq!(
            ok("https://Archipelago.GG/"),
            Some("https://archipelago.gg".into())
        );
        assert_eq!(
            ok("https://h.test:8443"),
            Some("https://h.test:8443".into())
        );
        for bad in [
            "http://archipelago.gg",
            "https://user@archipelago.gg",
            "https://u:p@archipelago.gg",
            "https://archipelago.gg/api",
            "https://archipelago.gg/?x=1",
            "https://archipelago.gg/#x",
            "ftp://archipelago.gg",
            "archipelago.gg",
            "",
        ] {
            assert_eq!(ok(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn fetch_rejects_a_base_that_is_not_an_origin() {
        let m = mock(&[], false).await;
        let t = WebTracker {
            base: format!("{}/evil", m.base),
            room_id: None,
            tracker_id: "FakeTracker".into(),
        };
        assert_eq!(fetch_checked(&t).await, Err(InvalidUrl));
        assert!(m.seen().is_empty());
    }

    #[test]
    fn errors_serialise_as_plain_strings() {
        assert_eq!(
            serde_json::to_string(&InvalidUrl).unwrap(),
            r#""InvalidUrl""#
        );
    }

    /// Hits the real WebHost: `AMETHYST_ROOM_URL=… cargo test --lib webtracker -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_room() {
        let url = std::env::var("AMETHYST_ROOM_URL").expect("set AMETHYST_ROOM_URL");
        let page = resolve_room_page(&url).await.unwrap();
        println!(
            "server: {}",
            if page.server.is_some() { "yes" } else { "no" }
        );
        let totals = fetch_totals(&page.web_tracker).await.unwrap();
        let checked = fetch_checked(&page.web_tracker).await.unwrap();
        println!(
            "totals: {} slots, checked: {} slots",
            totals.len(),
            checked.len()
        );
        assert!(!totals.is_empty());
    }
}
