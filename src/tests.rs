//! End-to-end checks against stand-ins: a tiny HTTP server that answers like Spotify's Web API,
//! a WebSocket that talks like Soloist, and the real interface driven by simulated clicks.
use crate::app::*;
use crate::claude::{self, Book, Day, Fault, Taste, Verdict};
use crate::config::Config;
use crate::gfx::canvas::Cmd;
use crate::model::*;
use crate::spotify::{api::{ApiError, Http}, auth, soloist};
use crate::{Shell, ui, win};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc::channel};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    auth: String,
    /// The whole head, for checks on other headers.
    head: String,
    body: String,
}
type Log = Arc<Mutex<Vec<Req>>>;
struct Mock {
    base: String,
    log: Log,
}
impl Mock {
    fn new(f: impl Fn(&Req) -> (u16, Vec<u8>) + Send + Sync + 'static) -> Mock {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (log, f): (Log, _) = (Arc::default(), Arc::new(f));
        let keep = log.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (f, log) = (f.clone(), log.clone());
                std::thread::spawn(move || serve(s, &*f, &log));
            }
        });
        Mock { base, log: keep }
    }
    fn http(&self) -> Http {
        Http::new(&self.base, &self.base)
    }
    fn count(&self, method: &str, path: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|r| r.method == method && r.path.starts_with(path)).count()
    }
    fn last(&self, method: &str, path: &str) -> Req {
        self.log.lock().unwrap().iter().rev().find(|r| r.method == method && r.path.starts_with(path)).cloned().unwrap_or_else(|| panic!("no {method} {path}"))
    }
}
fn serve(mut s: TcpStream, f: &dyn Fn(&Req) -> (u16, Vec<u8>), log: &Log) {
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let (mut b, mut c) = (vec![], [0u8; 4096]);
    let end = loop {
        if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4 }
        match s.read(&mut c) { Ok(n) if n > 0 => b.extend_from_slice(&c[..n]), _ => return }
    };
    let head = String::from_utf8_lossy(&b[..end]).to_string();
    let field = |k: &str| head.lines().find_map(|l| l.split_once(':').filter(|h| h.0.eq_ignore_ascii_case(k)).map(|h| h.1.trim().to_string())).unwrap_or_default();
    let len: usize = field("content-length").parse().unwrap_or(0);
    while b.len() < end + len {
        match s.read(&mut c) { Ok(n) if n > 0 => b.extend_from_slice(&c[..n]), _ => break }
    }
    let mut first = head.split_whitespace();
    let r = Req { method: first.next().unwrap().into(), path: first.next().unwrap().into(), auth: field("authorization"), head: head.to_lowercase(), body: String::from_utf8_lossy(&b[end..]).into() };
    log.lock().unwrap().push(r.clone());
    let (code, body) = f(&r);
    let extra = if code == 429 { "Retry-After: 1\r\n" } else { "" };
    let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
    let _ = s.write_all(&body);
}
fn tokens(access: &str, expires: u64) -> auth::Tokens {
    auth::Tokens { client_id: "0123456789abcdef0123456789abcdef".into(), access: access.into(), refresh: "r1".into(), expires }
}
fn ok(v: Value) -> (u16, Vec<u8>) {
    (200, v.to_string().into_bytes())
}
/// A 4x4 24-bit bitmap, enough to go through the real image decoder.
fn bmp() -> Vec<u8> {
    let mut b = b"BM".to_vec();
    b.extend(102u32.to_le_bytes()); b.extend([0; 4]); b.extend(54u32.to_le_bytes()); b.extend(40u32.to_le_bytes());
    b.extend(4i32.to_le_bytes()); b.extend(4i32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(24u16.to_le_bytes());
    b.extend([0; 24]);
    for i in 0..16 { b.extend([200, 60 + i * 8, 40]) }
    b
}

// ---- a small Spotify ----

fn song(n: usize, base: &str) -> Value {
    json!({
        "uri": format!("spotify:track:t{n}"), "id": format!("t{n}"), "name": format!("Song {n}"), "duration_ms": 180_000 + n * 1000, "explicit": n % 5 == 0, "is_local": false, "type": "track",
        "artists": [{ "id": format!("ar{}", n % 3), "name": format!("Artist {}", n % 3), "uri": format!("spotify:artist:ar{}", n % 3) }],
        "album": record(n / 4, base),
    })
}
fn record(n: usize, base: &str) -> Value {
    json!({
        "uri": format!("spotify:album:al{n}"), "id": format!("al{n}"), "name": format!("Album {n}"), "release_date": "2024-03-01", "total_tracks": 4, "album_type": "album", "type": "album",
        "artists": [{ "id": "ar0", "name": "Artist 0" }], "images": [{ "url": format!("{base}/img/{n}.bmp"), "width": 640, "height": 640 }],
    })
}
fn paged(path: &str, total: usize, f: impl Fn(usize) -> Value) -> Value {
    let q = |k: &str, d: usize| path.split(['?', '&']).find_map(|p| p.strip_prefix(k)).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (off, lim) = (q("offset=", 0), q("limit=", 20));
    let end = (off + lim).min(total);
    json!({ "items": (off..end).map(f).collect::<Vec<_>>(), "offset": off, "limit": lim, "total": total, "next": if end < total { json!("https://api/next") } else { Value::Null } })
}
/// Answers the calls the app makes, in the shapes Spotify documents.
fn spotify(playing: Arc<AtomicBool>) -> Mock {
    spotify_and(playing, Arc::default())
}
/// The same, with this PC in the device list once it is linked, one request late.
fn spotify_and(playing: Arc<AtomicBool>, linked: Arc<AtomicBool>) -> Mock {
    let late = AtomicBool::new(false);
    let base: Arc<Mutex<String>> = Arc::default();
    let b2 = base.clone();
    let m = Mock::new(move |r| {
        let b = b2.lock().unwrap().clone();
        let p = r.path.as_str();
        let list = |n: usize, mine: bool| json!({ "uri": format!("spotify:playlist:pl{n}"), "id": format!("pl{n}"), "name": format!("Mix {n}"), "type": "playlist",
            "owner": { "id": if mine { "me1" } else { "other" }, "display_name": "Someone" }, "images": [{ "url": format!("{b}/img/9.bmp"), "width": null }], "items": { "total": 3 }, "collaborative": false });
        if p.starts_with("/img/") { return (200, bmp()) }
        match (r.method.as_str(), p.split('?').next().unwrap()) {
            ("GET", "/me") => ok(json!({ "id": "me1", "display_name": "Test Listener", "images": [] })),
            ("GET", "/me/tracks") => ok(paged(p, 120, |i| json!({ "added_at": "2026-01-01", "track": song(i, &b) }))),
            ("GET", "/me/albums") => ok(paged(p, 7, |i| json!({ "album": record(i, &b) }))),
            ("GET", "/me/following") => ok(json!({ "artists": { "items": [{ "id": "ar1", "name": "Artist 1", "uri": "spotify:artist:ar1", "type": "artist", "images": [] }], "next": null, "cursors": { "after": null }, "total": 1 } })),
            ("GET", "/me/playlists") => ok(paged(p, 2, |i| list(i, i == 0))),
            ("GET", "/me/top/tracks") => ok(paged(p, 9, |i| song(i + 20, &b))),
            ("GET", "/me/top/artists") => ok(json!({ "items": [{ "id": "ar2", "name": "Artist 2", "uri": "spotify:artist:ar2", "type": "artist", "images": [] }] })),
            ("GET", "/me/player/recently-played") => ok(json!({ "items": [{ "track": song(1, &b) }, { "track": song(1, &b) }, { "track": song(8, &b) }] })),
            ("GET", "/me/player") => if playing.load(Ordering::Relaxed) {
                ok(json!({ "is_playing": true, "progress_ms": 61_000, "shuffle_state": true, "repeat_state": "context", "item": song(3, &b), "context": { "uri": "spotify:playlist:pl0" },
                    "device": { "id": "dev1", "name": "Kitchen", "is_active": true, "volume_percent": 35 } }))
            } else { (204, vec![]) },
            ("GET", "/me/player/devices") => {
                let mut d = json!([{ "id": "dev1", "name": "Kitchen", "type": "Speaker", "is_active": true, "volume_percent": 35 }, { "id": null, "name": "Broken" }]);
                if linked.load(Ordering::Relaxed) && late.swap(true, Ordering::Relaxed) {
                    d.as_array_mut().unwrap().push(json!({ "id": "pc1", "name": "Dashify", "type": "Computer", "is_active": false }));
                }
                ok(json!({ "devices": d }))
            }
            ("GET", "/me/player/queue") => ok(json!({ "currently_playing": null, "queue": [song(4, &b), song(5, &b)] })),
            ("GET", "/me/library/contains") => ok(json!([false])),
            ("GET", "/playlists/pl0") => ok(list(0, true)),
            ("GET", "/playlists/pl0/items") => ok(paged(p, 3, |i| if i == 1 { json!({ "item": null }) } else { json!({ "item": song(i, &b) }) })),
            ("GET", "/playlists/pl1/items") => (403, json!({ "error": { "status": 403, "message": "Forbidden" } }).to_string().into_bytes()),
            ("GET", "/albums/al2") => { let mut a = record(2, &b); a["tracks"] = paged("?limit=50", 4, |i| { let mut t = song(8 + i, &b); t.as_object_mut().unwrap().remove("album"); t }); ok(a) }
            ("GET", "/artists/ar1") => ok(json!({ "id": "ar1", "name": "Artist 1", "uri": "spotify:artist:ar1", "type": "artist", "images": [] })),
            ("GET", "/artists/ar1/albums") => ok(paged(p, 14, |i| record(i, &b))),
            ("GET", "/search") => ok(json!({ "tracks": { "items": [song(30, &b), null] }, "albums": { "items": [record(1, &b)] }, "artists": { "items": [] }, "playlists": { "items": [null, list(1, false)] } })),
            ("PUT" | "POST" | "DELETE", _) => (204, vec![]),
            _ => (404, json!({ "error": { "status": 404, "message": "Not found" } }).to_string().into_bytes()),
        }
    });
    *base.lock().unwrap() = m.base.clone();
    m
}
fn quiet() -> Config {
    Config { use_soloist: false, quality: 0, ..Default::default() }
}
fn signed_in(m: &Mock) -> App {
    let h = m.http();
    h.adopt(tokens("good", u64::MAX / 2));
    let mut a = App::with_http(quiet(), true, h);
    a.start(false);
    a
}
/// Only a guard against hanging: a busy build server can be many times slower than a PC.
const PATIENCE: Duration = Duration::from_secs(40);
#[track_caller]
fn until(a: &mut App, what: &str, f: impl Fn(&App) -> bool) {
    let t = Instant::now();
    while !f(a) {
        assert!(t.elapsed() < PATIENCE, "timed out waiting for: {what}");
        a.update(true);
        std::thread::sleep(Duration::from_millis(3));
    }
}

// ---- Web API ----

#[test]
fn tests_never_see_the_saved_session() {
    assert!(!Http::default().signed_in());
}

#[test]
fn sign_in_checks_state_and_trades_the_code_with_pkce() {
    let m = Mock::new(|_| ok(json!({ "access_token": "A", "refresh_token": "R", "expires_in": 3600 })));
    let h = m.http();
    let a = auth::begin(&m.base, "0123456789abcdef0123456789abcdef").unwrap();
    let q = |k: &str| a.url.split(['?', '&']).find_map(|p| p.strip_prefix(&format!("{k}="))).unwrap().to_string();
    assert!(a.url.starts_with(&format!("{}/authorize?", m.base)) && q("code_challenge_method") == "S256" && !q("code_challenge").is_empty());
    let port: u16 = q("redirect_uri").split("%3A").last().unwrap().split("%2F").next().unwrap().parse().unwrap();
    let state = q("state");
    let visit = move |path: String| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).unwrap();
        let mut o = String::new();
        let _ = s.read_to_string(&mut o);
        o
    };
    let t = std::thread::spawn(move || {
        let forged = visit("/callback?code=evil&state=wrong".into());
        let icon = visit("/favicon.ico".into());
        (forged, icon, visit(format!("/callback?code=c%2F1&state={state}")))
    });
    let got = auth::finish(&h, a, &Arc::default()).unwrap();
    let (forged, _, good) = t.join().unwrap();
    assert!(forged.contains("does not belong") && good.contains("signed in"));
    assert_eq!((got.access.as_str(), got.refresh.as_str()), ("A", "R"));
    assert_eq!(m.log.lock().unwrap().len(), 1, "the forged callback must not reach the token endpoint");
    let b = m.last("POST", "/api/token").body;
    assert!(b.contains("grant_type=authorization_code") && b.contains("code=c%2F1") && b.contains("code_verifier=") && !b.contains("client_secret"));
}

#[test]
fn sign_in_can_be_cancelled_and_declined() {
    let m = Mock::new(|_| ok(json!({})));
    let a = auth::begin(&m.base, "x").unwrap();
    assert!(matches!(auth::finish(&m.http(), a, &Arc::new(AtomicBool::new(true))), Err(ApiError::Other(s)) if s.contains("cancelled")));
}

#[test]
fn expired_tokens_refresh_once_and_rejected_ones_sign_out() {
    let m = Mock::new(|r| match r.path.as_str() {
        "/api/token" => { std::thread::sleep(Duration::from_millis(60)); ok(json!({ "access_token": "new", "expires_in": 3600 })) }
        _ if r.auth == "Bearer new" => ok(json!({ "id": "me1", "display_name": "N" })),
        _ => (401, b"{}".to_vec()),
    });
    let h = Arc::new(m.http());
    h.adopt(tokens("old", 0));
    let ts: Vec<_> = (0..6).map(|_| { let h = h.clone(); std::thread::spawn(move || h.me().unwrap().name) }).collect();
    assert!(ts.into_iter().all(|t| t.join().unwrap() == "N"));
    assert_eq!(m.count("POST", "/api/token"), 1);

    // Revoked early: the server says 401 although the clock says it is fine.
    let h = m.http();
    h.adopt(tokens("revoked", u64::MAX / 2));
    assert_eq!(h.me().unwrap().name, "N");

    let dead = Mock::new(|_| (400, json!({ "error": "invalid_grant" }).to_string().into_bytes()));
    let h = dead.http();
    h.adopt(tokens("old", 0));
    assert_eq!(h.me().unwrap_err(), ApiError::SignedOut);
    assert!(!h.signed_in());
}

#[test]
fn rate_limits_are_respected() {
    let n = Arc::new(Mutex::new(0));
    let k = n.clone();
    let m = Mock::new(move |_| { let mut n = k.lock().unwrap(); *n += 1; if *n == 1 { (429, b"{}".to_vec()) } else { ok(json!({ "id": "x" })) } });
    let h = m.http();
    h.adopt(tokens("t", u64::MAX / 2));
    let t = Instant::now();
    h.me().unwrap();
    assert!(t.elapsed() >= Duration::from_secs(1), "must wait as long as Retry-After asks");

    let m = Mock::new(|_| (429, json!({ "error": { "reason": "QUOTA_EXCEEDED", "message": "q" } }).to_string().into_bytes()));
    let h = m.http();
    h.adopt(tokens("t", u64::MAX / 2));
    assert!(matches!(h.me(), Err(ApiError::Quota(_))));
    assert!(matches!(h.liked(""), Err(ApiError::Quota(_))));
    assert_eq!(m.log.lock().unwrap().len(), 1, "after the quota is used up nothing more may be sent");
}

#[test]
fn library_loads_pages_and_details() {
    let m = spotify(Arc::default());
    let mut a = signed_in(&m);
    until(&mut a, "home", |a| a.recent.loaded && a.top_tracks.loaded && a.playlists.loaded && matches!(&a.account, Account::In(p) if p.name == "Test Listener"));
    assert_eq!(a.recent.items.len(), 2, "repeats are folded");
    assert_eq!((a.playlists.items[0].mine, a.playlists.items[1].mine), (true, false));

    a.act(Act::Go(View::Liked));
    until(&mut a, "first page", |a| a.liked.items.len() == 50);
    assert_eq!((a.liked.total, a.liked.items[0].name.as_str(), a.liked.items[0].album.name.as_str()), (120, "Song 0", "Album 0"));
    a.act(Act::More(View::Liked));
    until(&mut a, "second page", |a| a.liked.items.len() == 100);
    a.act(Act::More(View::Liked));
    until(&mut a, "last page", |a| a.liked.items.len() == 120 && a.liked.next.is_none());

    a.act(Act::Go(View::Detail(Kind::Album, "al2".into())));
    until(&mut a, "album", |a| a.details[&(Kind::Album, "al2".into())].tracks.loaded);
    let d = &a.details[&(Kind::Album, "al2".into())];
    assert_eq!((d.tracks.items.len(), d.tracks.items[0].album.name.as_str(), d.card.as_ref().unwrap().name.as_str()), (4, "Album 2", "Album 2"));

    a.act(Act::Go(View::Detail(Kind::Playlist, "pl0".into())));
    until(&mut a, "own playlist", |a| a.details[&(Kind::Playlist, "pl0".into())].tracks.loaded);
    assert_eq!(a.details[&(Kind::Playlist, "pl0".into())].tracks.items.len(), 2, "removed songs are skipped");
    a.act(Act::Go(View::Detail(Kind::Playlist, "pl1".into())));
    until(&mut a, "someone else's playlist", |a| a.details[&(Kind::Playlist, "pl1".into())].tracks.error.is_some());
    assert!(a.signed_in(), "a forbidden playlist is not a lost session");

    a.act(Act::Go(View::Detail(Kind::Artist, "ar1".into())));
    until(&mut a, "artist", |a| a.details[&(Kind::Artist, "ar1".into())].albums.items.len() == 10);
    a.act(Act::More(View::Detail(Kind::Artist, "ar1".into())));
    until(&mut a, "more releases", |a| a.details[&(Kind::Artist, "ar1".into())].albums.items.len() == 14);

    // Typing sends one search, not one per letter.
    for q in ["s", "so", "son", "song"] { a.act(Act::Query(q.into())) }
    until(&mut a, "search", |a| a.found.is_some());
    assert_eq!((m.count("GET", "/search"), a.found.as_ref().unwrap().1.tracks.len()), (1, 1));
    assert!(m.last("GET", "/search").path.contains("q=song"));
    a.act(Act::Back);
    assert_eq!(a.view, View::Detail(Kind::Artist, "ar1".into()));
}

#[test]
fn remote_control_follows_and_drives_another_device() {
    let on = Arc::new(AtomicBool::new(true));
    let m = spotify(on);
    let mut a = signed_in(&m);
    until(&mut a, "playback", |a| a.now.is_some());
    assert_eq!((a.now.as_ref().unwrap().name.as_str(), a.playing, a.volume, a.shuffle, a.repeat), ("Song 3", true, 35, true, Repeat::Context));
    assert!((61_000..64_000).contains(&a.position()));
    until(&mut a, "cover and palette", |a| a.art.is_some());

    a.act(Act::Toggle);
    until(&mut a, "pause sent", |_| m.count("PUT", "/me/player/pause") == 1);
    for v in [40, 45, 50] { a.act(Act::Volume(v, true)) }
    until(&mut a, "volume sent", |_| m.count("PUT", "/me/player/volume") > 0);
    assert!(m.count("PUT", "/me/player/volume") == 1 && m.last("PUT", "/me/player/volume").path.ends_with("=50"));
    a.act(Act::Seek(5000));
    a.act(Act::Next);
    until(&mut a, "seek and next", |_| m.count("PUT", "/me/player/seek?position_ms=5000") == 1 && m.count("POST", "/me/player/next") == 1);

    a.act(Act::Go(View::Liked));
    until(&mut a, "liked", |a| a.liked.loaded);
    let t = a.liked.items.clone();
    a.act(Act::Play { tracks: t, at: 2, context: None });
    until(&mut a, "play sent", |_| m.count("PUT", "/me/player/play") == 1);
    let b: Value = serde_json::from_str(&m.last("PUT", "/me/player/play").body).unwrap();
    assert_eq!((b["uris"][0].as_str(), b["uris"].as_array().unwrap().len()), (Some("spotify:track:t2"), 48));
    let ctx = a.liked.items.clone();
    a.act(Act::Play { tracks: ctx, at: 1, context: Some("spotify:playlist:pl0".into()) });
    until(&mut a, "context play sent", |_| m.count("PUT", "/me/player/play") == 2);
    let b: Value = serde_json::from_str(&m.last("PUT", "/me/player/play").body).unwrap();
    assert_eq!((b["context_uri"].as_str(), b["offset"]["uri"].as_str()), (Some("spotify:playlist:pl0"), Some("spotify:track:t1")));

    let t = a.liked.items[0].clone();
    a.act(Act::Heart(t.uri.clone(), Some(t)));
    until(&mut a, "unsave", |_| m.count("DELETE", "/me/library?uris=spotify%3Atrack%3At0") == 1);
    assert_eq!((a.liked.total, a.saved["spotify:track:t0"]), (119, false));

    a.act(Act::Open(Pop::Devices));
    until(&mut a, "devices", |a| a.devices.len() == 1);
    a.act(Act::Open(Pop::Queue));
    until(&mut a, "queue", |a| a.queue.len() == 2);
    a.act(Act::SignOut);
    assert!(a.view == View::Welcome && a.now.is_none() && a.liked.items.is_empty());
}

#[test]
fn a_dead_session_returns_to_sign_in() {
    let m = Mock::new(|r| if r.path == "/api/token" { (400, json!({ "error": "invalid_grant" }).to_string().into_bytes()) } else { (401, b"{}".to_vec()) });
    let mut a = signed_in(&m);
    until(&mut a, "sign-out", |a| a.account == Account::Out);
    assert!(a.view == View::Welcome && a.sign_in_error.is_some());
}

// ---- Soloist ----

#[test]
fn soloist_events_and_commands_cross_the_socket() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let entity = |uri: &str, name: &str| json!({ "uri": uri, "decorations": { "identity": { "name": name } } });
    let mut item = entity("spotify:track:x1", "Glass");
    item["decorations"]["creators"] = json!([{ "entity": entity("spotify:artist:a1", "Maker") }]);
    item["decorations"]["parent"] = json!({ "entity": entity("spotify:album:b1", "Record") });
    item["decorations"]["parent"]["entity"]["decorations"]["visual_identity"] = json!({ "cover": [{ "size": "small", "url": "s" }, { "size": "xlarge", "url": "x" }] });
    item["decorations"]["playback"] = json!({ "duration_ms": 200_000, "content_ratings": ["explicit"] });
    let server = std::thread::spawn(move || {
        let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
        let mut got = vec![];
        let mut next = |ws: &mut tungstenite::WebSocket<TcpStream>| loop {
            if let Ok(tungstenite::Message::Text(t)) = ws.read() { got.push(serde_json::from_str::<Value>(&t).unwrap()); break }
        };
        next(&mut ws);
        for v in [
            json!({ "type": "auth_state", "logged_in": true, "device_name": "Dashify", "is_active": false }),
            json!({ "type": "playback_state", "status": "playing", "item": item, "position": { "position_ms": 1500, "speed": 0 }, "volume": 42, "options": { "shuffle": true, "repeat": "track" },
                "audio_quality": { "tier": "lossless", "source_bit_depth": 24 }, "context": { "uri": "spotify:album:b1" } }),
            json!({ "type": "something_new", "x": 1 }),
        ] { ws.send(tungstenite::Message::text(v.to_string())).unwrap() }
        ws.send(tungstenite::Message::text("not json")).unwrap();
        for _ in 0..2 { next(&mut ws) }
        ws.close(None).unwrap();
        let _ = ws.flush();
        let _ = ws.read();
        got
    });
    let (tx, rx) = channel();
    let (heard, sink) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(Some(tx))));
    let keep = heard.clone();
    let why = soloist::converse(port, &rx, &|s| if let soloist::Status::Heard(h) = s {
        let done = h.iter().any(|x| matches!(x, Heard::Track(_)));
        keep.lock().unwrap().extend(h);
        if done && let Some(tx) = &*sink.lock().unwrap() {
            tx.send(json!({ "type": "command", "command": "pause" })).unwrap();
            tx.send(json!({ "type": "command", "command": "seek", "position_ms": 9 })).unwrap();
        }
    }, || None).unwrap();
    let got = server.join().unwrap();
    assert_eq!(got.iter().map(|v| v["command"].as_str().unwrap()).collect::<Vec<_>>(), ["get_state", "pause", "seek"]);
    assert!(why.contains("closed"));
    let h = heard.lock().unwrap();
    let t = h.iter().find_map(|x| if let Heard::Track(t) = x { Some(t) } else { None }).unwrap();
    assert_eq!((t.name.as_str(), t.by().as_str(), t.album.name.as_str(), t.thumb.as_str(), t.cover.as_str(), t.ms, t.explicit), ("Glass", "Maker", "Record", "s", "x", 200_000, true));
    assert!(h.iter().any(|x| matches!(x, Heard::At { ms: 1500, age: 0 })) && h.iter().any(|x| matches!(x, Heard::Volume(42))));
    assert!(h.iter().any(|x| matches!(x, Heard::Quality(q) if q == "Lossless 24-bit")) && h.iter().any(|x| matches!(x, Heard::Repeat(Repeat::Track))));
}

/// A player that behaves as Spotify documents: it refuses everything until an account is linked.
fn player(linked: Arc<AtomicBool>) -> (u16, Arc<Mutex<Vec<Value>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (port, obeyed) = (l.local_addr().unwrap().port(), Arc::<Mutex<Vec<Value>>>::default());
    let keep = obeyed.clone();
    std::thread::spawn(move || {
        let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
        ws.get_ref().set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let state = |on: bool| tungstenite::Message::text(json!({ "type": "auth_state", "logged_in": on, "is_active": on, "device_name": "Dashify" }).to_string());
        let mut was = linked.load(Ordering::Relaxed);
        ws.send(state(was)).unwrap();
        loop {
            let on = linked.load(Ordering::Relaxed);
            if std::mem::replace(&mut was, on) != on && ws.send(state(on)).is_err() { break }
            match ws.read() {
                Ok(tungstenite::Message::Text(_)) if !on => ws.send(tungstenite::Message::text(json!({ "type": "error", "message": "command requires authentication" }).to_string())).unwrap(),
                Ok(tungstenite::Message::Text(t)) => keep.lock().unwrap().push(serde_json::from_str(&t).unwrap()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    });
    (port, obeyed)
}
/// Signed in, with songs on hand and a player on this PC that may or may not have an account.
fn with_player(linked: &Arc<AtomicBool>) -> (App, Mock, Arc<Mutex<Vec<Value>>>, Vec<Track>) {
    let m = spotify_and(Arc::default(), linked.clone());
    let mut a = signed_in(&m);
    a.act(Act::Go(View::Liked));
    until(&mut a, "liked", |a| a.liked.loaded);
    let (port, obeyed) = player(linked.clone());
    a.attach_soloist(port);
    let t = a.liked.items.clone();
    (a, m, obeyed, t)
}

#[test]
fn a_song_waits_until_this_pc_is_linked() {
    let linked = Arc::new(AtomicBool::new(false));
    let (mut a, m, _, t) = with_player(&linked);
    a.act(Act::Play { tracks: t, at: 2, context: None });
    assert!(!a.playing && a.now.is_none(), "nothing may look like it plays");
    assert!(a.toast.is_some());
    until(&mut a, "the missing step", |a| a.pop == Some(Pop::Devices));
    assert_eq!((a.solo.clone(), a.waiting()), (Solo::Pair, Some("Song 2")));

    let mut r = Rig(Shell::new(a));
    r.run(40, win::AWAY);
    assert!(r.sees("One step left") && r.sees("Then “Song 2” starts here.") && r.sees("Kitchen") && r.sees("Playback settings"));
    assert!(r.sees("Shows as unavailable?"));
    if let Ok(d) = std::env::var("DASHIFY_SHOTS") { r.0.gfx.as_ref().unwrap().save_png(&format!("{d}/u1.png")).unwrap() }
    let mut a = r.0.app;
    // The list keeps looking while it is open, and stops when it closes.
    let asked = m.count("GET", "/me/player/devices");
    let t0 = Instant::now();
    while m.count("GET", "/me/player/devices") == asked {
        assert!(t0.elapsed() < PATIENCE, "the open list never looked again");
        a.update(true);
        std::thread::sleep(Duration::from_millis(20));
    }

    // From here on, pressing play shows it at once.
    a.act(Act::Close);
    a.act(Act::Toggle);
    assert!(a.pop == Some(Pop::Devices) && !a.playing);

    linked.store(true, Ordering::Relaxed);
    until(&mut a, "the song", |_| m.count("PUT", "/me/player/play") == 1);
    let r = m.last("PUT", "/me/player/play");
    let b: Value = serde_json::from_str(&r.body).unwrap();
    assert!(r.path.contains("device_id=pc1"), "{}", r.path);
    assert_eq!(b["uris"][0], "spotify:track:t2");
    assert!(a.solo == Solo::Ready && a.pop.is_none() && a.playing && a.waiting().is_none());
    assert_eq!(a.now.as_ref().unwrap().name, "Song 2");
}

#[test]
fn an_album_waits_too_and_another_device_can_take_over() {
    let linked = Arc::new(AtomicBool::new(false));
    let (mut a, _m, obeyed, _) = with_player(&linked);
    until(&mut a, "no account", |a| a.solo == Solo::Pair);
    let c = Card { uri: "spotify:album:al2".into(), id: "al2".into(), name: "Album 2".into(), kind: Kind::Album, sub: String::new(), cover: String::new(), total: 4, mine: true };
    a.act(Act::PlayCard(c));
    assert_eq!(a.waiting(), Some("Album 2"));
    linked.store(true, Ordering::Relaxed);
    let seen = obeyed.clone();
    until(&mut a, "the album", |_| seen.lock().unwrap().iter().any(|v| v["command"] == "play" && v["uri"] == "spotify:album:al2"));

    let (mut a, m, _, t) = with_player(&Arc::default());
    a.act(Act::Play { tracks: t, at: 1, context: None });
    until(&mut a, "devices", |a| a.pop == Some(Pop::Devices) && !a.devices.is_empty());
    a.act(Act::Device(a.devices[0].clone()));
    until(&mut a, "the song elsewhere", |_| m.count("PUT", "/me/player/play") == 1);
    assert!(m.last("PUT", "/me/player/play").path.contains("device_id=dev1") && a.playing);
}

/// An empty folder of its own for one test.
fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("dashify-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn soloist_gets_its_key_without_a_terminal() {
    let d = folder("key");
    let exe = d.join("stand-in.cmd");
    // Behaves like `soloist setup-api-key`: refuses while a player holds the folder.
    std::fs::write(&exe, "@echo off\r\nif exist \"%~dp0busy\" (echo Error: cannot lock data directory for API key setup 1>&2& exit /b 1)\r\n\
        if exist \"%~dp0picky\" (echo Error: cannot read API key 1>&2& exit /b 1)\r\nset /p K=\r\necho %1 %2 %K%>\"%~3\\got\"\r\n").unwrap();
    let got = || std::fs::read_to_string(d.join("got")).unwrap_or_default().trim().to_string();
    assert_eq!(soloist::save_key(&exe, &d, "first-key"), Ok(()));
    assert_eq!(got(), "setup-api-key --data-dir first-key");

    // A player that is still closing only delays it.
    std::fs::write(d.join("busy"), "").unwrap();
    let busy = d.join("busy");
    let t = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(500)); std::fs::remove_file(busy).unwrap() });
    assert_eq!(soloist::save_key(&exe, &d, "second-key"), Ok(()));
    assert!(got().ends_with("second-key"));
    t.join().unwrap();

    std::fs::write(d.join("picky"), "").unwrap();
    assert_eq!(soloist::save_key(&exe, &d, "third-key"), Err("Soloist says: cannot read API key".into()));
    assert!(soloist::save_key(&d.join("nothing.exe"), &d, "k").unwrap_err().contains("didn't start"));
    let _ = std::fs::remove_dir_all(&d);

    assert!(soloist::check_key("A-key_1", "id").is_ok());
    for (k, why) in [("", "Paste"), ("id", "Client ID"), ("two words", "no spaces"), ("kéy", "no spaces")] {
        assert!(soloist::check_key(k, "id").unwrap_err().contains(why), "{k}");
    }
}

#[test]
fn the_soloist_key_is_typed_in_settings() {
    let m = spotify(Arc::default());
    let mut a = signed_in(&m);
    a.cfg.client_id = "0123456789abcdef".into();
    a.solo = Solo::Pair;
    a.act(Act::Go(View::Settings));
    let mut r = Rig(Shell::new(a));
    let keep = |r: &Rig, n: &str| if let Ok(d) = std::env::var("DASHIFY_SHOTS") { r.0.gfx.as_ref().unwrap().save_png(&format!("{d}/{n}.png")).unwrap() };
    r.run(40, win::AWAY);
    keep(&r, "k1");
    r.click("Change API key");
    assert!(r.sees("Paste your Soloist API key") && r.sees("Get a key from Spotify") && !r.sees("Change API key"));
    assert!(r.sees("Change the Soloist API key") && !r.sees("Link this PC once"));
    keep(&r, "k2");
    // The box is ready to type in, and hides what is typed.
    r.typed("0123456789abcdef");
    assert!(r.sees("••••••••••••••••") && !r.sees("0123456789abcdef"));
    r.click("Save key");
    assert!(r.sees("That's your app's Client ID"));
    keep(&r, "k3");
    r.click("Cancel");
    assert!(r.sees("Change API key") && !r.sees("Client ID."));
    r.click("Change API key");
    assert!(!r.sees("•••"), "a cancelled key is forgotten");

    // Without a key there is nothing else to do, so the box is already there.
    r.0.app.act(Act::AskSoloKey(false));
    r.0.app.solo = Solo::Failed(soloist::NO_KEY.into());
    r.run(40, win::AWAY);
    assert!(r.sees("Soloist needs its API key") && r.sees("Save key") && !r.sees("Cancel"));
    keep(&r, "k4");
}

/// Runs the real Soloist with made-up keys. Needs LOCALAPPDATA in a temporary folder and DASHIFY_SOLOIST set to soloist.exe.
#[test]
#[ignore]
fn the_real_soloist_takes_a_key_while_running() {
    assert!(crate::config::dir().starts_with(std::env::temp_dir()), "this must not touch a real player's folder");
    let _ = std::fs::remove_dir_all(soloist::data_dir());
    let key_file = soloist::data_dir().join("credentials/api_key");
    let m = spotify(Arc::default());
    let h = m.http();
    h.adopt(tokens("good", u64::MAX / 2));
    let mut a = App::with_http(Config { use_soloist: true, soloist: std::env::var("DASHIFY_SOLOIST").unwrap(), quality: 0, ..Default::default() }, true, h);
    a.start(false);
    until(&mut a, "the missing key", |a| a.solo == Solo::Failed(soloist::NO_KEY.into()));
    a.act(Act::Go(View::Settings));
    let mut r = Rig(Shell::new(a));
    r.run(40, win::AWAY);
    r.click("Paste your Soloist API key");
    r.typed("made-up-key-number-one");
    r.key(ui::Key::Enter, false);
    until(&mut r.0.app, "the first key", |a| a.solo == Solo::Pair && !a.rekey);
    let first = std::fs::read(&key_file).unwrap();
    // This is the case that used to close the terminal: a player is running.
    r.run(40, win::AWAY);
    r.click("Change API key");
    r.typed("made-up-key-number-two");
    r.click("Save key");
    until(&mut r.0.app, "the second key", |a| a.solo == Solo::Pair && !a.rekey && !a.rekey_busy);
    assert_eq!(r.0.app.rekey_error, None);
    assert_ne!(std::fs::read(&key_file).unwrap(), first);
    // Starting again and again never trips over the last one.
    for _ in 0..4 { r.0.app.act(Act::StartSoloist) }
    until(&mut r.0.app, "the last start", |a| a.solo == Solo::Pair);
    let log = std::fs::read_to_string(soloist::log_file()).unwrap();
    assert!(log.contains("Started ZeroConf") || log.contains("waiting for login"), "{log}");
}

#[test]
fn the_player_log_never_holds_keys() {
    let key = "Ab3_".repeat(16);
    assert_eq!(soloist::mask(&format!("17:06:05 E [/f:47 ] login: token={key}, user \"x\" refused (12)")), "17:06:05 E [/f:47 ] login: <hidden>, user \"x\" refused (12)");
    assert_eq!(soloist::mask(&key), "<hidden>");
    assert_eq!(soloist::mask("Started ZeroConf service on port 59655 path /zc"), "Started ZeroConf service on port 59655 path /zc");
}

#[test]
fn a_saved_login_comes_back_quietly() {
    let linked = Arc::new(AtomicBool::new(false));
    let (mut a, _m, _, _) = with_player(&linked);
    until(&mut a, "no account yet", |a| a.solo == Solo::Pair);
    linked.store(true, Ordering::Relaxed);
    until(&mut a, "the login", |a| a.solo == Solo::Ready);
    let t = Instant::now();
    until(&mut a, "a few seconds", |_| t.elapsed() > Duration::from_millis(3300));
    assert!(a.pop.is_none() && a.toast.is_none(), "{:?}", a.toast);
}

// ---- the interface ----

struct Rig(Shell);
impl Rig {
    fn frame(&mut self, i: ui::Input) {
        self.0.app.update(true);
        self.0.ui.input = i;
        self.0.frame(1200, 800, 1.0, 1.0 / 60.0, None).unwrap();
    }
    fn run(&mut self, n: usize, mouse: (f32, f32)) {
        for _ in 0..n { self.frame(ui::Input { mouse, ..Default::default() }) }
    }
    fn texts(&self) -> Vec<(String, (f32, f32))> {
        // Topmost layer first, so a popover's label wins over the page beneath it.
        [&self.0.ui.pop, &self.0.ui.chrome, &self.0.ui.page].into_iter().flatten()
            .filter_map(|c| if let Cmd::Text { s, r, .. } = c { Some((s.clone(), (r.x + r.w.min(20.0) / 2.0, r.y + r.h / 2.0))) } else { None }).collect()
    }
    fn sees(&self, s: &str) -> bool {
        self.texts().iter().any(|t| t.0.contains(s))
    }
    #[track_caller]
    fn at(&self, s: &str) -> (f32, f32) {
        self.texts().into_iter().find(|t| t.0 == s).unwrap_or_else(|| panic!("“{s}” is not on screen: {:?}", self.texts().iter().map(|t| &t.0).collect::<Vec<_>>())).1
    }
    /// Scrolls the page until a text is in the middle of the window.
    fn bring(&mut self, s: &str) {
        for _ in 0..40 {
            let y = self.texts().into_iter().find(|t| t.0 == s).map(|t| t.1.1).unwrap_or(2000.0);
            if (250.0..500.0).contains(&y) { return self.run(40, win::AWAY) }
            self.frame(ui::Input { mouse: (700.0, 400.0), wheel: if y > 400.0 { -1.0 } else { 1.0 }, ..Default::default() });
            self.run(30, win::AWAY);
        }
        panic!("can't scroll to “{s}”");
    }
    /// Holds the button at one point, moves to another in steps, and lets go.
    fn drag(&mut self, a: (f32, f32), b: (f32, f32)) {
        self.run(2, a);
        self.frame(ui::Input { mouse: a, down: true, pressed: true, ..Default::default() });
        for i in 1..=12 {
            let k = i as f32 / 12.0;
            self.frame(ui::Input { mouse: (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k), down: true, ..Default::default() });
        }
        self.frame(ui::Input { mouse: b, released: true, ..Default::default() });
        self.run(60, win::AWAY);
    }
    fn press(&mut self, p: (f32, f32)) {
        self.run(2, p);
        self.frame(ui::Input { mouse: p, down: true, pressed: true, ..Default::default() });
        self.frame(ui::Input { mouse: p, released: true, ..Default::default() });
        self.run(30, p);
    }
    /// Presses a song's cover, left of its title, which plays it.
    #[track_caller]
    fn play(&mut self, s: &str) {
        let (x, y) = self.at(s);
        self.press((x - 44.0, y + 8.0));
    }
    #[track_caller]
    fn click(&mut self, s: &str) {
        let p = self.at(s);
        self.press(p);
    }
    fn key(&mut self, k: ui::Key, ctrl: bool) {
        self.frame(ui::Input { mouse: win::AWAY, keys: vec![(k, ctrl, false)], ..Default::default() });
        self.run(30, win::AWAY);
    }
    fn typed(&mut self, s: &str) {
        for c in s.chars() { self.frame(ui::Input { mouse: win::AWAY, text: c.to_string(), ..Default::default() }) }
        std::thread::sleep(Duration::from_millis(90));
        self.run(4, win::AWAY);
    }
}

#[test]
fn the_interface_works_by_mouse_and_keyboard() {
    use ui::Key;
    let mut r = Rig(Shell::new(App::with_http(quiet(), true, Http::new("http://127.0.0.1:1", "http://127.0.0.1:1"))));
    r.run(5, win::AWAY);
    r.click("Connect Spotify");
    assert!(r.sees("Redirect URI"));
    r.click("Sign in with Spotify");
    assert!(r.sees("A Client ID is 32 letters"), "an empty Client ID is explained, not sent");
    r.click("Back");
    r.click("Look around first");
    r.run(40, win::AWAY);
    assert!(r.0.app.demo() && r.sees("Recently played"));

    r.click("Liked Songs");
    assert_eq!(r.0.app.view, View::Liked);
    let second = r.0.app.liked.items[1].clone();
    r.play(&second.name);
    assert!(r.0.app.playing && r.0.app.now.as_ref().unwrap().uri == second.uri);
    r.key(Key::Space, false);
    assert!(!r.0.app.playing);
    r.key(Key::Right, true);
    assert!(r.0.app.playing && r.0.app.now.as_ref().unwrap().uri == r.0.app.liked.items[2].uri);

    // Right-click menu
    let p = r.at(&r.0.app.liked.items[4].name.clone());
    r.run(2, p);
    r.frame(ui::Input { mouse: p, right: true, ..Default::default() });
    r.run(30, p);
    r.click("Add to queue");
    assert_eq!(r.0.app.queue[0].uri, r.0.app.liked.items[4].uri);
    assert!(r.0.app.pop.is_none() && r.sees("to the queue"));

    r.click("Albums");
    let name = r.0.app.albums.items[1].name.clone();
    r.click(&name);
    assert!(matches!(r.0.app.view, View::Detail(Kind::Album, _)) && r.sees("Saved"));
    r.key(Key::Escape, false);
    r.0.app.act(Act::Back);
    assert_eq!(r.0.app.view, View::Albums);

    r.typed("/");
    r.typed("glass");
    assert_eq!((r.0.app.view.clone(), r.0.app.query.as_str()), (View::Search, "glass"));
    assert!(r.sees("Glass Orchard"));
    r.key(Key::Escape, false);
    r.typed("v");
    assert_eq!(r.0.app.query, "glass", "typing after Esc must not reach the search box");

    let viz = r.0.app.cfg.viz;
    r.key(Key::Char('V'), false);
    assert_eq!(r.0.app.cfg.viz, (viz + 1) % 6);
    r.key(Key::Char('6'), false);
    assert_eq!(r.0.app.cfg.viz, 5);
    r.key(Key::Char('F'), false);
    assert!(r.0.app.immersive);
    r.run(60, win::AWAY);
    assert!(!r.sees("Liked Songs"), "the sidebar leaves in visualizer mode");
    r.key(Key::Char('Q'), false);
    assert!(r.sees("Next up"));
    r.key(Key::Escape, false);
    assert!(r.0.app.pop.is_none() && r.0.app.immersive);
    r.key(Key::Escape, false);
    assert!(!r.0.app.immersive);

    // Every view, narrow and wide, with every popover, draws without trouble.
    r.0.l.edit = true;
    for v in [View::Home, View::Picks, View::Home, View::Liked, View::Albums, View::Artists, View::Settings, View::Search, View::Detail(Kind::Artist, "a1".into()), View::Detail(Kind::Playlist, "p2".into())] {
        r.0.app.act(Act::Go(v));
        for (w, h, k) in [(900, 600, 1.0), (1100, 700, 1.75), (2560, 1080, 1.0)] {
            r.0.ui.input = ui::Input { mouse: (400.0, 300.0), wheel: -2.0, ..Default::default() };
            r.0.frame(w, h, k, 1.0 / 60.0, None).unwrap();
        }
    }
}

#[test]
fn every_layer_reaches_the_screen() {
    crate::gfx::DRAW_ALL.set(true);
    let mut r = Rig(Shell::new(App::with_http(quiet(), true, Http::new("http://127.0.0.1:1", "http://127.0.0.1:1"))));
    r.0.app.enter_demo();
    for _ in 0..40 {
        r.run(1, win::AWAY);
        std::thread::sleep(Duration::from_millis(4));
    }
    let px = r.0.gfx.as_ref().unwrap().pixels().unwrap();
    let lit = |x0: usize, y0: usize, w: usize, h: usize| {
        let mut v: Vec<u32> = (y0..y0 + h).flat_map(|y| (x0..x0 + w).map(move |x| (y * 1200 + x) * 4)).map(|i| px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32).collect();
        v.sort_unstable();
        (v[v.len() / 2], *v.last().unwrap())
    };
    assert!(lit(900, 300, 280, 200).0 > 20, "the visualizer shows behind the page");
    assert!(lit(20, 500, 200, 120).0 > 20, "the sidebar glass is drawn");
    let hello = r.texts().into_iter().find(|t| t.0.starts_with("Good ")).unwrap().0;
    let (x, y) = r.at(&hello);
    assert!(lit(x as usize - 8, y as usize - 14, 160, 28).1 > 700, "page text is drawn");
}

// ---- the home page ----

fn layout(r: &Rig) -> Vec<(String, Size)> {
    r.0.app.cfg.home.iter().map(|m| (m.what.key(), m.size)).collect()
}

#[test]
fn the_home_page_can_be_rearranged() {
    use ui::Key;
    let mut r = Rig(Shell::new(App::with_http(quiet(), true, Http::new("http://127.0.0.1:1", "http://127.0.0.1:1"))));
    r.0.app.enter_demo();
    r.run(40, win::AWAY);
    let keys = |r: &Rig| layout(r).into_iter().map(|m| m.0).collect::<Vec<_>>();
    assert_eq!(keys(&r), ["quick", "picks", "recent", "repeat", "artists"]);

    r.click("Edit");
    assert!(r.sees("Drag blocks to move them") && r.sees("Reset"));
    // A press on a block picks it up; it must not also open what is underneath.
    let p = r.at("Slow mornings");
    let under = (p.0 + 480.0, p.1.max(200.0));
    r.press(under);
    assert_eq!(r.0.app.view, View::Home);

    // Shortcuts below Daily picks
    let (a, b) = (r.at("Shortcuts"), r.at("Daily picks"));
    let page = |r: &Rig, s: &str| r.0.ui.page.iter().filter_map(|c| if let Cmd::Text { s: t, r: b, .. } = c { (t == s).then_some((b.x + 8.0, b.y + b.h / 2.0)) } else { None }).next_back().unwrap();
    let _ = b;
    let to = page(&r, "Daily picks");
    r.drag(a, (to.0, to.1 + 180.0));
    assert_eq!(keys(&r)[..3], ["picks", "quick", "recent"], "a dragged block lands where it was let go");
    // …and back to the top
    let a = r.at("Shortcuts");
    r.drag(a, (a.0, 100.0));
    assert_eq!(keys(&r)[..2], ["quick", "picks"]);

    // Letting go where it was changes nothing.
    let was = layout(&r);
    let a = r.at("Shortcuts");
    r.drag(a, (a.0 + 6.0, a.1 + 4.0));
    assert_eq!(layout(&r), was);

    r.click("Half");
    assert_eq!(layout(&r)[0], ("quick".into(), Size::Half));
    r.click("Visualizers");
    assert_eq!(layout(&r).last().unwrap(), &("visuals".to_string(), Size::Half));
    assert!(r.0.ui.scroll.values().any(|s| s.0 > 200.0), "the page follows the new block");
    r.click("Reset");
    assert_eq!(r.0.app.cfg.home, default_home());

    // Remove the first block with its cross
    r.0.ui.scroll.clear();
    r.run(30, win::AWAY);
    let y = r.at("Shortcuts").1;
    let x = r.0.ui.page.iter().filter_map(|c| if let Cmd::Icon { code: '\u{E711}', r: b, .. } = c { ((b.y + b.h / 2.0 - y).abs() < 8.0).then_some((b.x + b.w / 2.0, b.y + b.h / 2.0)) } else { None }).next().unwrap();
    r.press(x);
    assert_eq!(keys(&r), ["picks", "recent", "repeat", "artists"]);
    r.key(Key::Escape, false);
    assert!(!r.0.l.edit && !r.sees("Drag blocks to move them"));

    // Pinning from a page
    r.0.app.act(Act::Go(View::Detail(Kind::Playlist, "p1".into())));
    r.run(20, win::AWAY);
    r.click("Pin to Home");
    assert!(r.sees("On Home") && keys(&r).last().unwrap() == "pin:playlist:p1");
    r.click("On Home");
    assert_eq!(keys(&r).len(), 4);

    r.0.app.act(Act::Arrange(vec![]));
    r.0.app.act(Act::Go(View::Home));
    r.run(20, win::AWAY);
    assert!(r.sees("Your home page is empty"));
}

#[test]
fn home_loads_only_what_it_shows() {
    let m = spotify(Arc::default());
    let h = m.http();
    h.adopt(tokens("good", u64::MAX / 2));
    let pin = |k, i: &str, size| Module { what: What::Pin(k, i.into()), size };
    let cfg = Config { home: vec![Module { what: What::Liked, size: Size::Half }, pin(Kind::Album, "al2", Size::Tall), pin(Kind::Playlist, "pl0", Size::Half)], ..quiet() };
    let mut a = App::with_http(cfg, true, h);
    a.start(false);
    until(&mut a, "liked songs and pins", |a| !a.liked.items.is_empty() && a.card_of(Kind::Album, "al2").is_some() && a.card_of(Kind::Playlist, "pl0").is_some() && a.details.get(&(Kind::Album, "al2".into())).is_some_and(|d| d.tracks.items.len() == 4));
    for _ in 0..40 {
        a.update(true);
        std::thread::sleep(Duration::from_millis(3));
    }
    assert_eq!((m.count("GET", "/me/tracks"), m.count("GET", "/albums/al2")), (1, 1));
    assert_eq!((m.count("GET", "/me/top"), m.count("GET", "/me/player/recently-played"), m.count("GET", "/me/albums")), (0, 0, 0), "hidden blocks cost nothing");
}

// ---- Claude ----

const KEY: &str = "sk-ant-test-0123456789abcdef";
fn said(stop: &str, content: Value) -> Value {
    json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-6", "stop_reason": stop, "content": content,
        "usage": { "input_tokens": 20_000, "output_tokens": 5_000, "server_tool_use": { "web_search_requests": 3 } } })
}
fn set(songs: &[(&str, &str)]) -> Value {
    let picks: Vec<Value> = songs.iter().map(|(t, a)| json!({ "title": t, "artist": a, "year": 2026, "why": "Listen for the bass.", "source": "https://example.com/review" })).collect();
    let text = json!({ "idea": "Low ends", "note": "All bass.", "picks": picks }).to_string();
    said("end_turn", json!([{ "type": "text", "text": "Let me look." }, { "type": "server_tool_use", "id": "s1", "name": "web_search", "input": { "query": "new" } }, { "type": "text", "text": text }]))
}
fn claude_at(m: &Mock) -> claude::Client {
    let mut c = claude::Client::new(&m.base);
    c.patience = Duration::ZERO;
    c
}
/// A stand-in that gives one scripted answer after the other.
fn script(answers: Vec<(u16, Value)>) -> Mock {
    let left = Mutex::new(answers.into_iter());
    Mock::new(move |_| { let (c, v) = left.lock().unwrap().next().expect("one request too many"); (c, v.to_string().into_bytes()) })
}
fn fan() -> Book {
    Book { taste: Taste { love: vec!["dub".into()], avoid: vec!["ska".into()], about: "Loud is fine.".into(), reach: 2 }, ..Default::default() }
}
fn choose(answers: Vec<(u16, Value)>, model: usize) -> (Result<Day, Fault>, Vec<Req>) {
    let m = script(answers);
    let r = claude_at(&m).choose(KEY, &claude::MODELS[model], &fan(), "2026-12-28");
    let log = m.log.lock().unwrap().clone();
    (r, log)
}
#[test]
fn claude_is_asked_properly() {
    let (r, log) = choose(vec![(200, set(&[("Deep", "One"), ("deep!", "ONE"), ("", "Nobody"), ("Deeper", "Two")]))], 0);
    let d = r.unwrap();
    assert_eq!(d.picks.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Deep", "Deeper"], "repeats and blanks are dropped");
    assert_eq!((d.idea.as_str(), d.model.as_str(), d.date.as_str(), d.picks[0].source.as_str()), ("Low ends", "Opus 5.6", "2026-12-28", "https://example.com/review"));
    assert!((d.cost - (0.08 + 0.10 + 0.03)).abs() < 1e-9, "{}", d.cost);
    let (q, b): (&Req, Value) = (&log[0], serde_json::from_str(&log[0].body).unwrap());
    assert!(q.head.contains(&format!("x-api-key: {KEY}")) && q.head.contains("anthropic-version: 2026-10-21") && q.head.contains("content-type: application/json"));
    assert_eq!((q.path.as_str(), b["model"].as_str(), b["fallbacks"].as_str()), ("/v1/messages", Some("claude-opus-5-6"), Some("default")));
    assert_eq!(b["tools"][0]["name"], "web_search");
    let s = &b["output_config"]["format"]["schema"];
    assert_eq!((s["additionalProperties"].as_bool(), s["properties"]["picks"]["items"]["additionalProperties"].as_bool()), (Some(false), Some(false)));
    let text = b["messages"][0]["content"].as_str().unwrap();
    for part in ["Monday 28 December 2026", "dub", "ska", "Loud is fine.", "somewhere I wouldn't find"] { assert!(text.contains(part), "{part}") }
    assert!(["temperature", "top_p", "thinking"].iter().all(|k| b.get(k).is_none()));

    let (_, log) = choose(vec![(200, set(&[("Deep", "One")]))], 2);
    assert!(!log[0].body.contains("fallbacks"), "Haiku has no fallback");
}

#[test]
fn claude_failures_are_handled() {
    let fine = || (200, set(&[("Deep", "One")]));
    let err = |c: u16, k: &str| (c, json!({ "type": "error", "error": { "type": k, "message": "no" } }));
    // Long searches come back in parts, and the container has to be handed back.
    let mut part = said("pause_turn", json!([{ "type": "server_tool_use", "id": "s1", "name": "web_search", "input": {} }]));
    part["container"] = json!({ "id": "cont_1", "expires_at": "2026-12-28T12:00:00Z" });
    let (r, log) = choose(vec![(200, part), fine()], 0);
    assert!((r.unwrap().cost - 0.42).abs() < 1e-9, "both parts are counted");
    let b: Value = serde_json::from_str(&log[1].body).unwrap();
    assert_eq!((b["container"].as_str(), b["messages"][1]["role"].as_str(), b["messages"][1]["content"][0]["id"].as_str()), (Some("cont_1"), Some("assistant"), Some("s1")));

    // Web search switched off for the organization
    let (r, log) = choose(vec![err(400, "invalid_request_error"), fine()], 0);
    assert!(r.is_ok() && log[0].body.contains("web_search") && !log[1].body.contains("web_search_2"));

    let (r, log) = choose(vec![(200, said("schema_enforcement_failed", json!([{ "type": "text", "text": "{" }]))), fine()], 0);
    assert!(r.is_ok() && log.len() == 2);
    assert!(choose(vec![err(529, "overloaded_error"), err(500, "api_error"), fine()], 0).0.is_ok(), "short outages are waited out");

    for (answers, want) in [
        (vec![(200, said("refusal", json!([])))], Fault::Refused),
        (vec![(200, said("max_tokens", json!([{ "type": "text", "text": "{\"idea\":" }])))], Fault::Garbled),
        (vec![(200, said("end_turn", json!([{ "type": "text", "text": "Sorry, no." }])))], Fault::Garbled),
        (vec![err(401, "authentication_error")], Fault::Key),
        (vec![err(402, "billing_error")], Fault::Billing),
        (vec![err(404, "not_found_error")], Fault::Denied),
        (vec![err(529, "overloaded_error"); 3], Fault::Busy),
        (vec![err(400, "invalid_request_error"); 2], Fault::Other(400)),
    ] {
        assert_eq!(choose(answers, 0).0.unwrap_err(), want);
    }
    assert_eq!(claude::Client::new("http://127.0.0.1:1").check(KEY), Err(Fault::Offline));
}

#[test]
fn daily_picks_from_key_to_playback() {
    let sp = spotify(Arc::default());
    let n = Mutex::new(0);
    let cl = Mock::new(move |r| {
        if !r.head.contains(KEY) { return (401, json!({ "type": "error", "error": { "type": "authentication_error", "message": "no" } }).to_string().into_bytes()) }
        if r.path.starts_with("/v1/models") { return ok(json!({ "data": [] })) }
        *n.lock().unwrap() += 1;
        ok(if *n.lock().unwrap() == 1 { set(&[("Song 30", "Artist 0"), ("Unfindable", "Nobody")]) } else { set(&[("Song 30", "Artist 0"), ("Other", "Someone")]) })
    });
    let h = sp.http();
    h.adopt(tokens("good", u64::MAX / 2));
    let mut a = App::with(quiet(), true, h, claude_at(&cl));
    a.start(false);
    until(&mut a, "the library", |a| !a.recent.items.is_empty() && !a.playlists.items.is_empty() && !a.top_tracks.items.is_empty());

    a.act(Act::ClaudeKey("hunter2".into()));
    assert!(a.key_error.as_ref().unwrap().contains("sk-ant-") && cl.log.lock().unwrap().is_empty(), "nonsense is not sent anywhere");
    a.act(Act::ClaudeKey("sk-ant-wrong-0123456789abcdef".into()));
    until(&mut a, "a rejected key", |a| !a.key_busy);
    assert!(!a.has_key() && a.key_error.as_ref().unwrap().contains("doesn't accept"));
    a.act(Act::ClaudeKey(format!("  {KEY}\n")));
    until(&mut a, "an accepted key", |a| a.has_key());
    assert!(a.key_error.is_none());
    for _ in 0..30 { a.update(true); }
    assert_eq!(cl.count("POST", "/v1/messages"), 0, "nothing is spent before there is a taste to go by");

    a.act(Act::Taste(Taste { love: vec!["dub".into()], ..Default::default() }));
    for _ in 0..30 { a.update(false); }
    assert_eq!(cl.count("POST", "/v1/messages"), 0, "nothing is spent while the window is hidden");
    a.act(Act::Daily(true));
    until(&mut a, "today's set", |a| a.book.days.first().is_some_and(|d| d.picks.iter().all(|p| p.looked)));
    let d = &a.book.days[0];
    assert_eq!((d.date.clone(), d.picks[0].track.as_ref().unwrap().uri.as_str(), d.picks[1].track.is_none()), (claude::today(), "spotify:track:t30", true));

    // Nothing Spotify returned may reach Claude.
    let sent = cl.last("POST", "/v1/messages");
    for s in ["Song ", "Album ", "Mix ", "Artist ", "Test Listener", "spotify"] { assert!(!sent.body.contains(s), "{s} was sent to Claude") }
    assert!(!sp.log.lock().unwrap().iter().any(|r| r.head.contains("sk-ant") || r.body.contains("sk-ant") || r.path.contains("sk-ant")));
    assert!(!format!("{} {}", a.cfg.to_json(), a.book.to_json()).contains("sk-ant"));

    a.act(Act::Daily(true));
    for _ in 0..40 { a.update(true); std::thread::sleep(Duration::from_millis(2)) }
    assert_eq!(cl.count("POST", "/v1/messages"), 1, "one set a day");

    a.act(Act::Judge { day: 0, pick: 0, verdict: Verdict::Loved });
    a.act(Act::NewPicks);
    until(&mut a, "a second set", |a| a.book.days.len() == 2 && !a.picking);
    let sent = cl.last("POST", "/v1/messages");
    assert!(sent.body.contains("Earlier picks I loved:\\nSong 30 by Artist 0") && sent.body.contains("Unfindable by Nobody"));
    assert_eq!(a.book.days[0].picks.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Other"], "a song is never suggested twice");

    a.act(Act::ForgetKey);
    a.act(Act::NewPicks);
    assert!(!a.has_key() && !a.picking);
}

#[test]
fn a_failing_key_does_not_run_up_a_bill() {
    let sp = spotify(Arc::default());
    let cl = Mock::new(|r| if r.path.starts_with("/v1/models") { ok(json!({ "data": [] })) } else { ok(said("max_tokens", json!([]))) });
    let h = sp.http();
    h.adopt(tokens("good", u64::MAX / 2));
    let mut a = App::with(quiet(), true, h, claude_at(&cl));
    a.start(false);
    a.book.taste.love.push("dub".into());
    a.act(Act::ClaudeKey(KEY.into()));
    until(&mut a, "the key", |a| a.has_key());
    for _ in 0..4 {
        a.act(Act::Daily(true));
        for _ in 0..60 { a.update(true); std::thread::sleep(Duration::from_millis(2)) }
    }
    assert_eq!(cl.count("POST", "/v1/messages"), 2, "two automatic tries a day at most");
    assert!(a.pick_error.as_ref().unwrap().contains("incomplete"));
}

#[test]
fn the_picks_page_works() {
    use ui::Key;
    let mut r = Rig(Shell::new(App::with_http(quiet(), true, Http::new("http://127.0.0.1:1", "http://127.0.0.1:1"))));
    r.0.app.enter_demo();
    r.0.app.act(Act::Go(View::Picks));
    r.run(40, win::AWAY);
    assert!(r.sees("Rooms you can hear"));
    let first = r.0.app.book.days[0].picks[0].clone();
    r.play(&first.title);
    assert_eq!(r.0.app.now.as_ref().unwrap().uri, first.track.unwrap().uri);
    let y = r.at("Rooms you can hear").1;
    let up = r.0.ui.page.iter().filter_map(|c| if let Cmd::Icon { code: '\u{E8E1}', r: b, .. } = c { (b.y > y).then_some((b.x + b.w / 2.0, b.y + b.h / 2.0)) } else { None }).next().unwrap();
    r.press(up);
    assert_eq!(r.0.app.book.days[0].picks[0].verdict, Verdict::Loved);
    r.press(up);
    assert_eq!(r.0.app.book.days[0].picks[0].verdict, Verdict::None, "a second click takes it back");

    // The taste editor, further down
    r.bring("Portishead, late Talk Talk, Pink Moon");
    let had = r.0.app.book.taste.love.len();
    r.click("Portishead, late Talk Talk, Pink Moon");
    for c in "Nina Simone, dub ,, Dub".chars() { r.frame(ui::Input { mouse: win::AWAY, text: c.to_string(), ..Default::default() }) }
    r.key(Key::Enter, false);
    let love = &r.0.app.book.taste.love;
    assert_eq!(love[had..], ["Nina Simone", "dub"]);
    r.click("Nina Simone");
    assert_eq!(r.0.app.book.taste.love.last().unwrap(), "dub");
    assert_eq!(r.0.app.book.taste.love.len(), had + 1);
    r.bring("Far out");
    r.click("Far out");
    assert_eq!(r.0.app.book.taste.reach, 2);

    // The key field never shows or copies what is in it.
    r.0.app.act(Act::Go(View::Settings));
    r.run(40, win::AWAY);
    r.click("Paste your API key");
    for c in "sk-ant-x".chars() { r.frame(ui::Input { mouse: win::AWAY, text: c.to_string(), ..Default::default() }) }
    r.run(3, win::AWAY);
    assert!(r.sees("••••••••") && !r.sees("sk-ant"));
    r.click("Connect");
    assert!(r.sees("Copy the whole key"));
}

#[test]
fn setting_up_claude_is_guided() {
    let sp = spotify(Arc::default());
    let (go, wait) = channel::<()>();
    let wait = Mutex::new(wait);
    let cl = Mock::new(move |r| {
        if r.path.starts_with("/v1/models") { return ok(json!({ "data": [] })) }
        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(5));
        (402, json!({ "type": "error", "error": { "type": "billing_error", "message": "no" } }).to_string().into_bytes())
    });
    let h = sp.http();
    h.adopt(tokens("good", u64::MAX / 2));
    let mut a = App::with(quiet(), true, h, claude_at(&cl));
    a.start(false);
    until(&mut a, "the library", |a| !a.recent.items.is_empty() && !a.top_tracks.items.is_empty());
    let mut r = Rig(Shell::new(a));
    // Set DASHIFY_SHOTS to a folder to look at these states.
    let keep = |r: &Rig, n: &str| if let Ok(d) = std::env::var("DASHIFY_SHOTS") { r.0.gfx.as_ref().unwrap().save_png(&format!("{d}/{n}.png")).unwrap() };
    r.run(60, win::AWAY);
    keep(&r, "c1");
    r.click("Set it up");
    assert_eq!(r.0.app.view, View::Picks);
    r.run(30, win::AWAY);
    keep(&r, "c2");
    r.click("Paste your API key");
    for c in KEY.chars() { r.frame(ui::Input { mouse: win::AWAY, text: c.to_string(), ..Default::default() }) }
    r.key(ui::Key::Enter, false);
    let t = Instant::now();
    while !r.0.app.has_key() {
        assert!(t.elapsed() < PATIENCE);
        r.run(1, win::AWAY);
    }
    r.run(30, win::AWAY);
    assert!(!r.sees("Paste your API key") && r.sees("Music you love"));
    r.click("Portishead, late Talk Talk, Pink Moon");
    for c in "dub".chars() { r.frame(ui::Input { mouse: win::AWAY, text: c.to_string(), ..Default::default() }) }
    r.0.app.cfg.daily = false;
    r.key(ui::Key::Enter, false);
    r.click("Choose today's songs");
    assert!(r.0.app.picking && r.sees("Claude is choosing"));
    keep(&r, "c3");
    go.send(()).unwrap();
    let t = Instant::now();
    while r.0.app.picking {
        assert!(t.elapsed() < PATIENCE);
        r.run(1, win::AWAY);
    }
    r.run(10, win::AWAY);
    assert!(r.sees("billing problem") && r.sees("Choose today's songs"));
    keep(&r, "c4");
}

/// Something that only appears under the pointer must not vanish when the pointer reaches it.
#[test]
fn the_full_screen_player_keeps_its_controls() {
    let mut r = Rig(Shell::new(App::new(quiet(), true)));
    r.0.app.start(true);
    r.0.app.act(Act::Toggle);
    r.key(ui::Key::Char('F'), false);
    r.run(420, win::AWAY); // seven seconds without touching the mouse
    assert!(r.0.app.immersive && r.0.app.playing && r.0.l.idle > 5.0);
    let long = r.0.app.now.as_ref().unwrap().ms / 1000;
    let long = format!("{}:{:02}", long / 60, long % 60);
    let solid = |r: &Rig, s: &str| r.0.ui.chrome.iter().any(|c| matches!(c, Cmd::Text { s: t, c, .. } if t == s && c.3 > 0.5));
    assert!(solid(&r, &long), "the scrubber's times stay readable");
    let zone = |r: &Rig, n: &str| r.0.ui.zone(ui::id(n, 0));
    for n in ["play", "prev", "next", "shuffle", "repeat", "seek", "cover"] {
        assert!(zone(&r, n).is_some(), "{n} is gone");
    }
    assert!(zone(&r, "beads").is_none() && zone(&r, "bead").is_none(), "the visualizer picker still leaves");

    // They work on the first try, without waking anything up first.
    let play = zone(&r, "play").unwrap();
    let p = (play.x + play.w / 2.0, play.y + play.h / 2.0);
    r.frame(ui::Input { mouse: p, ..Default::default() });
    r.frame(ui::Input { mouse: p, down: true, pressed: true, ..Default::default() });
    r.frame(ui::Input { mouse: p, released: true, ..Default::default() });
    r.run(1, p);
    assert!(!r.0.app.playing);
    let s = zone(&r, "seek").unwrap();
    r.press((s.x + s.w / 2.0, s.y + s.h / 2.0));
    let (at, ms) = (r.0.app.position() as f32, r.0.app.now.as_ref().unwrap().ms as f32);
    assert!((at / ms - 0.5).abs() < 0.02, "{at} of {ms}");
}

#[test]
fn hovered_controls_stay_put() {
    for (view, inside) in [(View::Albums, "Refraction Season"), (View::Artists, "Glass Orchard"), (View::Liked, "Undertone"), (View::Picks, "Long Ellipse")] {
        let mut r = Rig(Shell::new(App::new(quiet(), true)));
        r.0.app.start(true);
        r.0.app.act(Act::Go(view.clone()));
        r.run(60, win::AWAY);
        let card = matches!(view, View::Albums | View::Artists);
        if !card { r.bring(inside) }
        let (tx, ty) = r.at(inside);
        // Cards hang above their title; rows run to its right.
        let spots: Vec<(f32, f32)> = if card {
            (0..8).flat_map(|i| (0..10).map(move |j| (tx + 5.0 + i as f32 * 20.0, ty - 5.0 - j as f32 * 18.0))).collect()
        } else {
            (0..48).map(|i| (tx - 40.0 + i as f32 * 18.0, ty + 8.0)).collect()
        };
        let mut seen: Vec<(ui::Id, (f32, f32))> = vec![];
        for p in spots {
            r.run(12, p);
            let first = r.0.ui.hot;
            for n in 0..24 {
                r.run(1, p);
                assert_eq!(r.0.ui.hot, first, "{view:?}: what is under {p:?} changed after {n} more frames");
            }
            seen.push((first, p));
        }
        if view == View::Albums {
            // The round button plays the album; the rest of the cover opens it.
            let cover = seen[0].0;
            let button = seen.iter().find(|s| s.0 != cover && s.1.1 > ty - 60.0).expect("a play button on the cover").1;
            r.press(button);
            assert_eq!((r.0.app.view.clone(), r.0.app.playing), (View::Albums, true));
            r.press(button);
            assert!(!r.0.app.playing, "the same button pauses");
            r.press(seen[0].1);
            assert!(matches!(r.0.app.view, View::Detail(Kind::Album, _)));
        }
    }
}

#[test]
fn song_titles_open_their_album() {
    let mut r = Rig(Shell::new(App::new(quiet(), true)));
    r.0.app.start(true);
    let album = |t: &Track| View::Detail(Kind::Album, t.album.id.clone());

    // In a list, the words are the link and the rest of the row still plays.
    r.0.app.act(Act::Go(View::Liked));
    r.run(60, win::AWAY);
    r.bring("Undertone");
    let t = r.0.app.liked.items.iter().find(|t| t.name == "Undertone").unwrap().clone();
    let before = r.0.app.now.clone();
    r.click("Undertone");
    assert_eq!(r.0.app.view, album(&t));
    assert_eq!(r.0.app.now, before, "opening the album must not start the song");
    // On the album's own page there is nowhere to go, so the title plays like the rest of the row.
    r.run(40, win::AWAY);
    r.click("Undertone");
    assert_eq!((r.0.app.view.clone(), r.0.app.now.as_ref().map(|t| t.name.clone())), (album(&t), Some("Undertone".into())));
    r.0.app.act(Act::Go(View::Liked));
    r.run(60, win::AWAY);
    let row = r.0.app.liked.items.iter().find(|x| x.name != "Undertone" && r.texts().iter().any(|s| s.0 == x.name && (150.0..600.0).contains(&s.1.1))).unwrap().clone();
    let (x, y) = r.at(&row.name);
    r.press((x + 230.0, y));
    assert_eq!((r.0.app.view.clone(), r.0.app.now.clone().unwrap().name), (View::Liked, row.name.clone()));

    // The player bar, whose title is drawn above the page's.
    r.click(&row.name);
    assert_eq!(r.0.app.view, album(&row));

    // The full screen player steps aside, even when that album is the page underneath.
    r.0.app.act(Act::Immersive(true));
    r.run(90, (600.0, 300.0));
    if let Ok(d) = std::env::var("DASHIFY_SHOTS") {
        r.run(30, (60.0, 800.0 - 78.0 - 132.0 + 30.0));
        r.0.gfx.as_ref().unwrap().save_png(&format!("{d}/t2.png")).unwrap();
    }
    let big = r.texts().into_iter().filter(|s| s.0 == row.name).map(|s| s.1).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    r.press(big);
    assert_eq!((r.0.app.view.clone(), r.0.app.immersive), (album(&row), false));

    // The queue closes behind it.
    r.0.app.act(Act::Go(View::Home));
    r.0.app.act(Act::Open(Pop::Queue));
    r.run(60, win::AWAY);
    let next = r.0.app.queue[0].clone();
    r.click(&next.name);
    assert_eq!((r.0.app.view.clone(), r.0.app.pop.clone()), (album(&next), None));

    // Daily picks.
    r.0.app.act(Act::Go(View::Picks));
    r.run(60, win::AWAY);
    r.click("Long Ellipse");
    assert!(matches!(r.0.app.view, View::Detail(Kind::Album, _)), "{:?}", r.0.app.view);

    // Without an album there is no link.
    r.0.app.act(Act::Go(View::Liked));
    for t in &mut r.0.app.liked.items { t.album.id.clear() }
    r.0.app.now = None;
    r.run(60, win::AWAY);
    r.click(&row.name);
    assert_eq!((r.0.app.view.clone(), r.0.app.now.as_ref().map(|t| t.name.clone())), (View::Liked, Some(row.name.clone())));
    if let Ok(d) = std::env::var("DASHIFY_SHOTS") {
        r.0.app.act(Act::Go(View::Home));
        r.0.app.start(true);
        r.0.app.act(Act::Go(View::Liked));
        r.run(60, win::AWAY);
        r.bring("Undertone");
        let p = r.at("Undertone");
        r.run(40, p);
        r.0.gfx.as_ref().unwrap().save_png(&format!("{d}/t1.png")).unwrap();
    }
}

#[test]
fn playlist_names_match_loosely() {
    let names = ["Chill Lo-Fi Beats", "Café de Flore", "Beats to code to", "R&B Heat", "Offbeat", "2010s"];
    let find = |q: &str| matching(names.into_iter(), q);
    assert_eq!(find("beat"), [2, 0, 4], "names that start that way, then words, then anywhere");
    assert_eq!(find("BEATS chill"), [0], "every word, in any order");
    assert_eq!((find("lofi"), find("lo fi"), find("cafe"), find("CAFÉ"), find("r&b"), find("10s")), (vec![0], vec![0], vec![1], vec![1], vec![3], vec![5]));
    assert_eq!((find("zzz"), find("&&")), (vec![], vec![]));
    assert_eq!(find("  ").len(), names.len());
}

#[test]
fn the_sidebar_finds_playlists() {
    use ui::Key;
    let mut r = Rig(Shell::new(App::new(quiet(), true)));
    r.0.app.start(true);
    r.0.app.act(Act::Go(View::Liked));
    r.run(60, win::AWAY);
    assert!(r.sees("Slow mornings") && r.sees("Loud enough"));
    r.click("Search playlists");
    r.typed("NIGHT");
    r.run(30, win::AWAY);
    assert!(r.sees("Night drive") && !r.sees("Slow mornings"), "only what matches is left");
    assert_eq!(r.0.app.view, View::Liked, "narrowing the list leaves the page alone");
    r.click("Night drive");
    assert_eq!(r.0.app.view, View::Detail(Kind::Playlist, "p2".into()));

    // From the keyboard: reach it, type, open the first result, and leave.
    r.0.l.find.clear();
    r.frame(ui::Input { mouse: win::AWAY, keys: vec![(Key::Char('F'), true, true)], ..Default::default() });
    r.typed("rain");
    r.key(Key::Enter, false);
    assert_eq!(r.0.app.view, View::Detail(Kind::Playlist, "p3".into()));
    r.key(Key::Escape, false);
    assert!(r.0.l.find.is_empty() && r.0.ui.focus == 0 && r.sees("Slow mornings"), "Esc brings every playlist back");

    // Nothing found offers the full search.
    r.click("Search playlists");
    r.typed("prism");
    r.run(30, win::AWAY);
    assert!(r.sees("No playlist has that name."));
    r.click("Search everywhere");
    assert_eq!((r.0.app.view.clone(), r.0.app.query.as_str()), (View::Search, "prism"));
}

/// Long lists load in part; searching them has to cover the rest.
#[test]
fn playlist_search_reaches_past_what_is_loaded() {
    let m = Mock::new(|r| match r.path.split('?').next().unwrap() {
        "/me" => ok(json!({ "id": "me1", "display_name": "Test Listener", "images": [] })),
        "/me/playlists" => ok(paged(&r.path, 730, |i| json!({ "uri": format!("spotify:playlist:pl{i}"), "id": format!("pl{i}"), "name": format!("Mix {i}"), "type": "playlist",
            "owner": { "id": "me1", "display_name": "Someone" }, "images": [], "items": { "total": 3 }, "collaborative": false }))),
        _ => (404, b"{}".to_vec()),
    });
    let mut r = Rig(Shell::new(signed_in(&m)));
    until(&mut r.0.app, "the first 400", |a| a.playlists.items.len() >= 400 && !a.playlists.busy);
    r.run(30, win::AWAY);
    assert_eq!((r.0.app.playlists.items.len(), m.count("GET", "/me/playlists")), (400, 8), "the rest waits until it is needed");
    r.click("Search playlists");
    r.typed("mix 729");
    until(&mut r.0.app, "one more page", |a| !a.playlists.busy);
    assert!(!r.sees("No playlist has that name."), "it doesn't give up before everything is loaded");
    let t = Instant::now();
    while !r.sees("Mix 729") && t.elapsed() < PATIENCE {
        r.run(1, win::AWAY);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(r.sees("Mix 729"));
    assert_eq!(m.count("GET", "/me/playlists"), 15, "each page is asked for once");
}

#[test]
fn genre_chips_narrow_the_liked_songs() {
    let mut r = Rig(Shell::new(App::new(quiet(), true)));
    r.0.app.start(true);
    r.0.app.act(Act::Go(View::Liked));
    r.run(60, win::AWAY);
    assert!(r.sees("34 songs"));
    let jazz = |t: &Track| t.artists[0].name == "Ines Okonedo-Vale";
    let n = r.0.app.liked.items.iter().filter(|t| jazz(t)).count();
    assert!(n > 1 && n < 34);
    // The rarer genres wait behind More.
    assert!(!r.sees("Jazz"));
    r.click("More");
    r.click("Jazz");
    r.click("Less");
    assert!(r.sees("Jazz"), "the one that is on stays in sight");
    assert!(r.sees(&format!("{n} of 34 songs")));
    // Play uses what is shown.
    r.click("Play");
    assert!(r.0.app.playing && r.0.app.now.as_ref().is_some_and(jazz));
    // Another chip replaces it, and pressing the same one again brings everything back.
    r.click("Folk");
    assert!(!r.sees(&format!("{n} of 34 songs")) && r.sees("of 34 songs"));
    r.click("Folk");
    assert!(r.sees("34 songs") && !r.sees("of 34 songs"));
    // Signing out of the demo forgets the choice.
    r.click("Folk");
    r.0.app.act(Act::SignOut);
    r.run(3, win::AWAY);
    assert!(r.0.l.chips.on.is_none());
}

/// A genre has to cover songs that haven't been loaded yet, without fetching them until asked.
#[test]
fn a_genre_reaches_every_liked_song() {
    let m = Mock::new(|r| match r.path.split('?').next().unwrap() {
        "/me" => ok(json!({ "id": "me1", "display_name": "Test Listener", "images": [] })),
        // One Miles Davis song in every 40; the rest by someone no table knows.
        "/me/tracks" => ok(paged(&r.path, 330, |i| { let mut t = song(i, ""); if i % 40 == 7 { t["artists"] = json!([{ "id": "0kbYTNQb4Pb1rPbbaF0pT4", "name": "Miles Davis" }]) } json!({ "added_at": "2026-01-01", "track": t }) })),
        _ => (404, b"{}".to_vec()),
    });
    let mut r = Rig(Shell::new(signed_in(&m)));
    r.0.app.act(Act::Go(View::Liked));
    until(&mut r.0.app, "the first page", |a| a.liked.items.len() == 50);
    r.run(30, win::AWAY);
    assert_eq!(m.count("GET", "/me/tracks"), 1);
    assert!(r.sees("Other"), "songs without a known genre have a chip too");
    r.click("Jazz");
    for _ in 0..300 {
        r.run(1, win::AWAY);
        if r.sees("9 of 330 songs") { break }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(r.sees("9 of 330 songs"));
    assert_eq!((r.0.l.chips.shown.items.len(), m.count("GET", "/me/tracks")), (9, 7), "each page is asked for once");
}
