//! Spotify Web API client for the Personal tier as it stands in December 2026:
//! /playlists/{id}/items, /me/library, search capped at 10. Responses are read leniently,
//! because fields have come and gone several times this year.
use super::auth::{self, Tokens};
use crate::model::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    /// The session is gone; the user has to sign in again.
    SignedOut,
    /// The developer account's daily allowance is used up. Seconds until retry.
    Quota(u64),
    Busy(u64),
    /// 403/404: Spotify will not show this to a personal app.
    Hidden(String),
    Offline,
    Other(String),
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ApiError::SignedOut => write!(f, "Your Spotify session ended. Sign in again."),
            ApiError::Quota(s) => write!(f, "Spotify's request allowance for your app is used up. Try again in {} min.", s.div_ceil(60)),
            ApiError::Busy(s) => write!(f, "Spotify asked for a pause. Try again in {s} s."),
            ApiError::Hidden(m) => write!(f, "{m}"),
            ApiError::Offline => write!(f, "Can't reach Spotify. Check your connection."),
            ApiError::Other(m) => write!(f, "{m}"),
        }
    }
}
pub type Res<T> = std::result::Result<T, ApiError>;

pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub struct Http {
    agent: ureq::Agent,
    pub api: String,
    pub accounts: String,
    tokens: Mutex<Option<Tokens>>,
    /// Set after a quota error so the app stops asking instead of hammering.
    hold: Mutex<Option<Instant>>,
    persist: bool,
}

impl Default for Http {
    fn default() -> Self {
        let mut h = Http::new("https://api.spotify.com/v1", "https://accounts.spotify.com");
        // Tests must never use, change or forget the session of whoever runs them.
        if cfg!(test) { return h }
        h.persist = true;
        h.tokens = Mutex::new(auth::load());
        h
    }
}

impl Http {
    /// A client without a saved session, for tests and the public API of this module.
    pub fn new(api: &str, accounts: &str) -> Self {
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls).http_status_as_error(false).user_agent("Dashify/0.1")
            .timeout_connect(Some(Duration::from_secs(8))).timeout_global(Some(Duration::from_secs(25)))
            .build().new_agent();
        Http { agent, api: api.into(), accounts: accounts.into(), tokens: Mutex::new(None), hold: Mutex::new(None), persist: false }
    }
    pub fn set_tokens(&self, t: Option<Tokens>) {
        if self.persist {
            match &t {
                Some(t) => auth::save(t),
                None => auth::forget(),
            }
        }
        *self.tokens.lock().unwrap() = t;
    }
    pub fn signed_in(&self) -> bool {
        self.tokens.lock().unwrap().is_some()
    }
    /// Whether this sign-in may change playlists.
    pub fn edits_lists(&self) -> bool {
        self.tokens.lock().unwrap().as_ref().is_some_and(Tokens::edits_lists)
    }
    #[cfg(test)]
    pub fn adopt(&self, t: Tokens) {
        *self.tokens.lock().unwrap() = Some(t);
    }

    pub fn token(&self, form: &[(&str, &str)]) -> Res<Value> {
        let mut r = self.agent.post(format!("{}/api/token", self.accounts)).send_form(form.iter().copied()).map_err(|_| ApiError::Offline)?;
        let code = r.status().as_u16();
        let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap_or_default()).unwrap_or(Value::Null);
        match (code, v["error"].as_str()) {
            (200, _) => Ok(v),
            (_, Some("invalid_grant")) => Err(ApiError::SignedOut),
            (_, Some("invalid_client")) => Err(ApiError::Other("Spotify doesn't recognise that Client ID. Check it in the dashboard.".into())),
            (429 | 500.., _) => Err(ApiError::Busy(10)),
            (_, e) => Err(ApiError::Other(format!("Spotify sign-in failed ({})", v["error_description"].as_str().or(e).unwrap_or("no details")))),
        }
    }

    /// A valid access token, refreshed under the lock so parallel requests refresh once.
    fn bearer(&self, stale: Option<&str>) -> Res<String> {
        let mut g = self.tokens.lock().unwrap();
        let t = g.as_ref().ok_or(ApiError::SignedOut)?;
        if t.expires > auth::now() + 60 && stale != Some(t.access.as_str()) {
            return Ok(t.access.clone());
        }
        match auth::refresh(self, t) {
            Ok(n) => {
                if self.persist {
                    auth::save(&n);
                }
                let a = n.access.clone();
                *g = Some(n);
                Ok(a)
            }
            Err(ApiError::SignedOut) => {
                *g = None;
                if self.persist {
                    auth::forget();
                }
                Err(ApiError::SignedOut)
            }
            Err(e) => Err(e),
        }
    }

    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Res<Value> {
        if let Some(t) = *self.hold.lock().unwrap() && t > Instant::now() {
            return Err(ApiError::Quota((t - Instant::now()).as_secs() + 1));
        }
        let mut stale: Option<String> = None;
        for attempt in 0..4 {
            let tok = self.bearer(stale.as_deref())?;
            let req = ureq::http::Request::builder().method(method).uri(format!("{}{path}", self.api)).header("Authorization", format!("Bearer {tok}"));
            let text = body.as_ref().map(Value::to_string).unwrap_or_default();
            let sent = if method == "GET" {
                self.agent.run(req.body(()).unwrap())
            } else {
                self.agent.run(req.header("Content-Type", "application/json").body(text).unwrap())
            };
            let mut r = match sent {
                Ok(r) => r,
                // Only reads are safe to repeat after a dropped connection.
                Err(_) if attempt == 0 && method == "GET" => continue,
                Err(_) => return Err(ApiError::Offline),
            };
            let code = r.status().as_u16();
            let wait = r.headers().get("retry-after").and_then(|h| h.to_str().ok()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(2);
            let v: Value = r.body_mut().with_config().limit(24 << 20).read_to_string().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
            let msg = v["error"]["message"].as_str().unwrap_or("").to_string();
            match code {
                200..=299 => return Ok(v),
                401 if stale.is_none() => stale = Some(tok),
                401 => return Err(ApiError::SignedOut),
                429 if v["error"]["reason"] == "QUOTA_EXCEEDED" => {
                    *self.hold.lock().unwrap() = Some(Instant::now() + Duration::from_secs(wait.clamp(30, 3600)));
                    return Err(ApiError::Quota(wait));
                }
                429 if attempt < 2 && wait <= 6 => std::thread::sleep(Duration::from_secs(wait)),
                429 => return Err(ApiError::Busy(wait)),
                500..=599 if attempt < 1 && method == "GET" => std::thread::sleep(Duration::from_millis(600)),
                403 | 404 => return Err(ApiError::Hidden(if msg.is_empty() { "Spotify doesn't make this available".into() } else { msg })),
                _ => return Err(ApiError::Other(format!("Spotify answered {code}{}{msg}", if msg.is_empty() { "" } else { ": " }))),
            }
        }
        Err(ApiError::Other("Spotify kept failing. Try again in a moment.".into()))
    }
    fn get(&self, path: &str) -> Res<Value> {
        self.call("GET", path, None)
    }

    pub fn image(&self, url: &str) -> Res<Vec<u8>> {
        let mut r = self.agent.get(url).call().map_err(|_| ApiError::Offline)?;
        if r.status().as_u16() != 200 {
            return Err(ApiError::Other(format!("image {}", r.status())));
        }
        r.body_mut().with_config().limit(8 << 20).read_to_vec().map_err(|_| ApiError::Offline)
    }

    pub fn me(&self) -> Res<Profile> {
        let v = self.get("/me")?;
        let id = text(&v["id"]);
        Ok(Profile { name: v["display_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&id).into(), image: pick(&v["images"], 100), id })
    }
    pub fn playlists(&self, at: &str, me: &str) -> Res<Page<Card>> {
        let v = self.get(&format!("/me/playlists?limit=50&offset={}", num(at)))?;
        Ok(page(&v, |p| playlist(p, me)))
    }
    /// A few liked songs from anywhere in the library, without loading the rest.
    pub fn lucky(&self, total: u32, n: usize) -> Res<Vec<Track>> {
        let mut o: Vec<Track> = vec![];
        for _ in 0..n {
            let v = self.get(&format!("/me/tracks?limit=1&offset={}", crate::run::random() % total.max(1) as u64))?;
            o.extend(list(&v["items"], |i| track(&i["track"], None)).into_iter().filter(|t| !t.local));
        }
        o.dedup_by(|a, b| a.uri == b.uri);
        Ok(o)
    }
    pub fn liked(&self, at: &str) -> Res<Page<Track>> {
        let v = self.get(&format!("/me/tracks?limit=50&offset={}", num(at)))?;
        Ok(page(&v, |i| track(&i["track"], None)))
    }
    pub fn albums(&self, at: &str) -> Res<Page<Card>> {
        let v = self.get(&format!("/me/albums?limit=50&offset={}", num(at)))?;
        Ok(page(&v, |i| album(&i["album"])))
    }
    pub fn artists(&self, after: &str) -> Res<Page<Card>> {
        let v = self.get(&format!("/me/following?type=artist&limit=50{}", if after.is_empty() { String::new() } else { format!("&after={}", enc(after)) }))?;
        let a = &v["artists"];
        Ok(Page {
            items: list(&a["items"], artist),
            next: a["cursors"]["after"].as_str().filter(|_| !a["next"].is_null()).map(str::to_string),
            total: a["total"].as_u64().unwrap_or(0) as u32,
        })
    }
    pub fn top_tracks(&self) -> Res<Vec<Track>> {
        Ok(list(&self.get("/me/top/tracks?time_range=short_term&limit=20")?["items"], |t| track(t, None)))
    }
    pub fn top_artists(&self) -> Res<Vec<Card>> {
        Ok(list(&self.get("/me/top/artists?time_range=medium_term&limit=20")?["items"], artist))
    }
    pub fn recent(&self) -> Res<Vec<Track>> {
        let mut seen = std::collections::HashSet::new();
        let v = self.get("/me/player/recently-played?limit=50")?;
        Ok(list(&v["items"], |i| track(&i["track"], None)).into_iter().filter(|t| seen.insert(t.uri.clone())).collect())
    }
    pub fn playlist(&self, id: &str, me: &str) -> Res<Card> {
        playlist(&self.get(&format!("/playlists/{}", enc(id)))?, me).ok_or(ApiError::Hidden("That playlist is unavailable".into()))
    }
    pub fn playlist_items(&self, id: &str, at: &str) -> Res<Page<Track>> {
        let v = self.get(&format!("/playlists/{}/items?limit=50&offset={}&additional_types=track", enc(id), num(at)))?;
        // `item` is current; `track` is its deprecated alias.
        Ok(page(&v, |i| track(if i["item"].is_object() { &i["item"] } else { &i["track"] }, None)))
    }
    pub fn album(&self, id: &str) -> Res<(Card, Page<Track>)> {
        let v = self.get(&format!("/albums/{}", enc(id)))?;
        let c = album(&v).ok_or(ApiError::Hidden("That album is unavailable".into()))?;
        Ok((c, page(&v["tracks"], |t| track(t, Some(&v)))))
    }
    pub fn album_items(&self, id: &str, at: &str, of: &Card) -> Res<Page<Track>> {
        let v = self.get(&format!("/albums/{}/tracks?limit=50&offset={}", enc(id), num(at)))?;
        let parent = json!({ "id": of.id, "name": of.name, "images": [{ "url": of.cover, "width": 640 }] });
        Ok(page(&v, |t| track(t, Some(&parent))))
    }
    pub fn artist(&self, id: &str) -> Res<Card> {
        artist(&self.get(&format!("/artists/{}", enc(id)))?).ok_or(ApiError::Hidden("That artist is unavailable".into()))
    }
    pub fn artist_albums(&self, id: &str, at: &str) -> Res<Page<Card>> {
        Ok(page(&self.get(&format!("/artists/{}/albums?include_groups=album,single&limit=10&offset={}", enc(id), num(at)))?, album))
    }
    pub fn search(&self, q: &str, me: &str) -> Res<Found> {
        let v = self.get(&format!("/search?type=track,album,artist,playlist&limit=10&q={}", enc(q)))?;
        Ok(Found {
            tracks: list(&v["tracks"]["items"], |t| track(t, None)),
            albums: list(&v["albums"]["items"], album),
            artists: list(&v["artists"]["items"], artist),
            playlists: list(&v["playlists"]["items"], |p| playlist(p, me)),
        })
    }
    /// Finds one song by name. `None` when nothing on Spotify matches both title and artist.
    pub fn find(&self, title: &str, by: &str) -> Res<Option<Track>> {
        let plain = |s: &str| s.replace(['"', ':'], " ");
        let (t, b) = (plain(title), plain(by));
        // The strict query usually answers; the loose one catches titles Spotify words differently.
        for q in [format!("track:\"{t}\" artist:\"{b}\""), format!("{t} {b}")] {
            let v = self.get(&format!("/search?type=track&limit=10&q={}", enc(&q)))?;
            let mut hits: Vec<Track> = list(&v["tracks"]["items"], |t| track(t, None)).into_iter().filter(|t| alike(t, title, by)).collect();
            // Prefer the plain recording over live takes and remixes nobody asked for.
            hits.sort_by_key(|t| if t.name.eq_ignore_ascii_case(title) { 0 } else { t.name.len() });
            if !hits.is_empty() {
                return Ok(Some(hits.swap_remove(0)));
            }
        }
        Ok(None)
    }
    /// Every song in a playlist, or `None` if Spotify doesn't say which they are.
    pub fn members(&self, id: &str) -> Res<Option<HashSet<String>>> {
        let mut o = HashSet::new();
        for n in 0..110 {
            let v = self.get(&format!("/playlists/{}/items?limit=100&offset={}&additional_types=track&fields=next,items(item(uri),track(uri))", enc(id), n * 100))?;
            let rows = v["items"].as_array().map(Vec::as_slice).unwrap_or_default();
            let had = o.len();
            o.extend(rows.iter().filter_map(|i| i["item"]["uri"].as_str().or(i["track"]["uri"].as_str())).map(str::to_string));
            if !rows.is_empty() && n == 0 && o.len() == had { return Ok(None) }
            if v["next"].is_null() { return Ok(Some(o)) }
        }
        Ok(None)
    }
    /// Puts a song into a playlist, at the end unless a place is given.
    pub fn enlist(&self, id: &str, uri: &str, at: Option<usize>) -> Res<()> {
        let mut b = json!({ "uris": [uri] });
        if let Some(i) = at { b["position"] = json!(i) }
        self.call("POST", &format!("/playlists/{}/items", enc(id)), Some(b)).map(|_| ())
    }
    /// Takes a song out of a playlist, every copy of it.
    pub fn unlist(&self, id: &str, uri: &str) -> Res<()> {
        self.call("DELETE", &format!("/playlists/{}/items", enc(id)), Some(json!({ "items": [{ "uri": uri }] }))).map(|_| ())
    }
    pub fn new_list(&self, name: &str, me: &str) -> Res<Card> {
        let v = self.call("POST", "/me/playlists", Some(json!({ "name": name, "description": "", "public": false, "collaborative": false })))?;
        let mut c = playlist(&v, me).ok_or(ApiError::Other("Spotify made the playlist but didn't say which it is".into()))?;
        c.mine = true;
        Ok(c)
    }
    pub fn contains(&self, uris: &[String]) -> Res<Vec<bool>> {
        let v = self.get(&format!("/me/library/contains?uris={}", enc(&uris.join(","))))?;
        Ok(v.as_array().map(|a| a.iter().map(|b| b.as_bool().unwrap_or(false)).collect()).unwrap_or_default())
    }
    pub fn keep(&self, uri: &str, on: bool) -> Res<()> {
        self.call(if on { "PUT" } else { "DELETE" }, &format!("/me/library?uris={}", enc(uri)), None).map(|_| ())
    }

    pub fn devices(&self) -> Res<Vec<Device>> {
        Ok(list(&self.get("/me/player/devices")?["devices"], |d| {
            Some(Device {
                id: d["id"].as_str()?.into(), name: text(&d["name"]), kind: text(&d["type"]),
                active: d["is_active"].as_bool().unwrap_or(false), volume: d["volume_percent"].as_u64().map(|v| v as u8),
            })
        }))
    }
    /// Current playback on any device; empty when nothing is playing anywhere.
    pub fn playback(&self) -> Res<Vec<Heard>> {
        let v = self.get("/me/player")?;
        if !v.is_object() {
            return Ok(vec![]);
        }
        let mut o = vec![];
        if let Some(t) = track(&v["item"], None) {
            o.push(Heard::Track(t));
        }
        let d = &v["device"];
        o.push(Heard::Device { name: text(&d["name"]), active: true, ready: true });
        if let Some(p) = v["volume_percent"].as_u64().or(d["volume_percent"].as_u64()) {
            o.push(Heard::Volume(p.min(100) as u8));
        }
        o.push(Heard::Playing(v["is_playing"].as_bool().unwrap_or(false)));
        o.push(Heard::At { ms: v["progress_ms"].as_u64().unwrap_or(0), age: 0 });
        o.push(Heard::Shuffle(v["shuffle_state"].as_bool().unwrap_or(false)));
        o.push(Heard::Repeat(match v["repeat_state"].as_str() { Some("track") => Repeat::Track, Some("context") => Repeat::Context, _ => Repeat::Off }));
        o.push(Heard::Context(text(&v["context"]["uri"])));
        Ok(o)
    }
    pub fn enqueue(&self, uri: &str) -> Res<()> {
        self.transport("POST", &format!("queue?uri={}", enc(uri)))
    }
    pub fn queue(&self) -> Res<Vec<Track>> {
        Ok(list(&self.get("/me/player/queue")?["queue"], |t| track(t, None)))
    }
    /// Starts `context` or `uris` at `ms` into the first song.
    pub fn play(&self, device: Option<&str>, context: Option<&str>, uris: &[String], at: Option<&str>, ms: u32) -> Res<()> {
        let q = device.map(|d| format!("?device_id={}", enc(d))).unwrap_or_default();
        let mut b = json!({});
        if let Some(c) = context {
            b["context_uri"] = c.into();
        } else if !uris.is_empty() {
            b["uris"] = json!(uris);
        }
        if let Some(a) = at {
            b["offset"] = json!({ "uri": a });
        }
        if ms > 0 {
            b["position_ms"] = ms.into();
        }
        self.call("PUT", &format!("/me/player/play{q}"), Some(b)).map(|_| ())
    }
    /// Turns Spotify's own shuffle on or off. A device that isn't playing yet may refuse, which is no reason not to play.
    pub fn mix(&self, on: bool, device: Option<&str>) {
        let _ = self.transport("PUT", &format!("shuffle?state={on}{}", device.map(|d| format!("&device_id={}", enc(d))).unwrap_or_default()));
    }
    pub fn transfer(&self, device: &str, play: bool) -> Res<()> {
        self.call("PUT", "/me/player", Some(json!({ "device_ids": [device], "play": play }))).map(|_| ())
    }
    /// Simple transport verbs: ("PUT", "pause"), ("POST", "next"), ("PUT", "seek?position_ms=1") ...
    pub fn transport(&self, method: &str, verb: &str) -> Res<()> {
        self.call(method, &format!("/me/player/{verb}"), None).map(|_| ())
    }
}

fn num(s: &str) -> u32 {
    s.parse().unwrap_or(0)
}
fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").into()
}
fn list<T>(v: &Value, f: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    v.as_array().map(|a| a.iter().filter_map(f).collect()).unwrap_or_default()
}
fn page<T>(v: &Value, f: impl Fn(&Value) -> Option<T>) -> Page<T> {
    let (off, lim) = (v["offset"].as_u64().unwrap_or(0), v["limit"].as_u64().unwrap_or(50));
    Page { items: list(&v["items"], f), next: v["next"].as_str().map(|_| (off + lim).to_string()), total: v["total"].as_u64().unwrap_or(0) as u32 }
}
/// The smallest image at least `want` wide, or else the largest there is.
fn pick(images: &Value, want: u64) -> String {
    let mut v: Vec<(u64, &str)> = images.as_array().into_iter().flatten().filter_map(|i| Some((i["width"].as_u64().unwrap_or(300), i["url"].as_str()?))).collect();
    v.sort_by_key(|x| x.0);
    v.iter().find(|x| x.0 >= want).or(v.last()).map(|x| x.1.to_string()).unwrap_or_default()
}
fn links(v: &Value) -> Vec<Link> {
    list(v, |a| Some(Link { name: a["name"].as_str()?.into(), id: text(&a["id"]) }))
}
/// Letters and digits only, without accents or trailing "(feat. …)" and "- Remastered" notes.
fn bare(s: &str) -> String {
    let low = s.to_lowercase();
    let cut = [" (", " [", " - ", " feat"].iter().filter_map(|m| low.find(m)).filter(|i| *i > 0).min().unwrap_or(low.len());
    fold(&low[..cut]).chars().filter(|c| c.is_alphanumeric()).collect()
}
fn alike(t: &Track, title: &str, by: &str) -> bool {
    let (a, b, by) = (bare(&t.name), bare(title), bare(by));
    let near = |x: &str, y: &str| !x.is_empty() && !y.is_empty() && (x == y || x.len().min(y.len()) > 3 && (x.starts_with(y) || y.starts_with(x)));
    let named = t.artists.iter().any(|x| { let x = bare(&x.name); near(&x, &by) || x.len() > 3 && by.contains(&x) });
    named && (near(&a, &b) || t.name.eq_ignore_ascii_case(title))
}
fn track(v: &Value, parent: Option<&Value>) -> Option<Track> {
    let name = v["name"].as_str()?;
    let al = if v["album"].is_object() { &v["album"] } else { parent.unwrap_or(&Value::Null) };
    Some(Track {
        uri: v["uri"].as_str()?.into(), name: name.into(), artists: links(&v["artists"]),
        album: Link { name: text(&al["name"]), id: text(&al["id"]) }, thumb: pick(&al["images"], 64), cover: pick(&al["images"], 600),
        ms: v["duration_ms"].as_u64().unwrap_or(0) as u32, explicit: v["explicit"].as_bool().unwrap_or(false), local: v["is_local"].as_bool().unwrap_or(false),
    })
}
fn album(v: &Value) -> Option<Card> {
    let by = links(&v["artists"]).iter().map(|a| a.name.clone()).collect::<Vec<_>>().join(", ");
    let year = v["release_date"].as_str().and_then(|d| d.get(..4)).unwrap_or("");
    Some(Card {
        kind: Kind::Album, id: v["id"].as_str()?.into(), uri: text(&v["uri"]), name: text(&v["name"]),
        sub: [by.as_str(), year].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("  ·  "),
        cover: pick(&v["images"], 300), total: v["total_tracks"].as_u64().unwrap_or(0) as u32, mine: true,
    })
}
fn artist(v: &Value) -> Option<Card> {
    Some(Card { kind: Kind::Artist, id: v["id"].as_str()?.into(), uri: text(&v["uri"]), name: text(&v["name"]), sub: "Artist".into(), cover: pick(&v["images"], 300), total: 0, mine: true })
}
fn playlist(v: &Value, me: &str) -> Option<Card> {
    let owner = &v["owner"];
    let mine = owner["id"].as_str() == Some(me) || v["collaborative"].as_bool().unwrap_or(false);
    let total = v["items"]["total"].as_u64().or(v["tracks"]["total"].as_u64()).unwrap_or(0) as u32;
    let by = owner["display_name"].as_str().or(owner["id"].as_str()).unwrap_or("Spotify");
    Some(Card {
        kind: Kind::Playlist, id: v["id"].as_str()?.into(), uri: text(&v["uri"]), name: text(&v["name"]),
        sub: if owner["id"].as_str() == Some(me) { "Playlist".into() } else { format!("By {by}") }, cover: pick(&v["images"], 300), total, mine,
    })
}

#[cfg(test)]
mod matching {
    use super::*;
    #[test]
    fn songs_match_by_name_despite_spelling() {
        let t = |n: &str, a: &str| Track { name: n.into(), artists: vec![Link { name: a.into(), id: String::new() }], ..Default::default() };
        assert!(alike(&t("Jóga", "Björk"), "Joga", "Bjork"));
        assert!(alike(&t("Teardrop - Remastered 2019", "Massive Attack"), "Teardrop", "Massive Attack"));
        assert!(alike(&t("Bloom (feat. X)", "Y Band"), "Bloom", "Y Band & X"));
        assert!(alike(&t("夜に駆ける", "YOASOBI"), "夜に駆ける", "YOASOBI"));
        assert!(!alike(&t("Teardrop", "Piano Tribute Players"), "Teardrop", "Massive Attack"));
        assert!(!alike(&t("Angel", "Massive Attack"), "Teardrop", "Massive Attack"));
        assert!(!alike(&t("If", "Bread"), "I", "Bread"));
    }
}
