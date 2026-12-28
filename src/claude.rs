//! Daily music picks from Claude, over the Messages API.
//!
//! Claude is told only what the listener typed into Dashify and how they judged its earlier picks.
//! Nothing that came from Spotify goes into a request: Spotify's developer terms forbid feeding its
//! data to AI models. The app looks the finished picks up on Spotify afterwards.
use crate::config;
use crate::model::{Link, Track};
use crate::spotify::auth;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub const KEY_PAGE: &str = "https://platform.claude.com/settings/keys";
const API: &str = "https://api.anthropic.com";

pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    /// Dollars per million tokens in and out, only used to show what a day cost.
    price: (f64, f64),
    /// Whether the API can hand a declined request to another model.
    fallback: bool,
}
pub const MODELS: [Model; 3] = [
    Model { id: "claude-opus-5-6", name: "Opus 5.6", price: (4.0, 20.0), fallback: true },
    Model { id: "claude-sonnet-5-6", name: "Sonnet 5.6", price: (2.0, 10.0), fallback: true },
    Model { id: "claude-haiku-5-5", name: "Haiku 5.5", price: (0.10, 0.50), fallback: false },
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    #[default]
    None,
    Loved,
    No,
    Known,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    /// As Claude wrote them. These, never Spotify's names, go into later requests.
    pub title: String,
    pub artist: String,
    pub year: u32,
    pub why: String,
    /// Page Claude found it on, if any.
    pub source: String,
    pub verdict: Verdict,
    /// What Spotify has under that name, once `looked`.
    pub track: Option<Track>,
    pub looked: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    pub date: String,
    pub idea: String,
    pub note: String,
    pub picks: Vec<Pick>,
    pub model: String,
    pub cost: f64,
}
/// The listener's own words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Taste {
    pub love: Vec<String>,
    pub avoid: Vec<String>,
    pub about: String,
    /// 0 stay close, 1 balanced, 2 go far.
    pub reach: usize,
}
impl Taste {
    pub fn ready(&self) -> bool {
        !self.love.is_empty() || self.about.trim().len() > 7
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    pub taste: Taste,
    /// Newest first.
    pub days: Vec<Day>,
    /// Automatic attempts on a date, so a failing key can't run up a bill.
    pub tries: (String, u32),
}

// ---- storage ----

fn key_file() -> PathBuf {
    config::dir().join("claude.bin")
}
pub fn load_key() -> Option<String> {
    if cfg!(test) { None } else { auth::unseal(key_file()).filter(|k| !k.is_empty()) }
}
pub fn save_key(k: Option<&str>) {
    if cfg!(test) {
        return;
    }
    match k {
        Some(k) => auth::seal(key_file(), k),
        None => { let _ = std::fs::remove_file(key_file()); }
    }
}

fn write_track(t: &Track) -> Value {
    json!({
        "uri": t.uri, "name": t.name, "artists": t.artists.iter().map(|a| json!([a.name, a.id])).collect::<Vec<_>>(), "album": [t.album.name, t.album.id],
        "thumb": t.thumb, "cover": t.cover, "ms": t.ms, "explicit": t.explicit,
    })
}
fn read_track(v: &Value) -> Option<Track> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let link = |v: &Value| Link { name: s(&v[0]), id: s(&v[1]) };
    Some(Track {
        uri: v["uri"].as_str()?.into(), name: s(&v["name"]), artists: v["artists"].as_array().map(|a| a.iter().map(link).collect()).unwrap_or_default(), album: link(&v["album"]),
        thumb: s(&v["thumb"]), cover: s(&v["cover"]), ms: v["ms"].as_u64().unwrap_or(0) as u32, explicit: v["explicit"].as_bool().unwrap_or(false), local: false,
    })
}
impl Book {
    pub fn to_json(&self) -> Value {
        let days: Vec<Value> = self.days.iter().enumerate().map(|(i, d)| json!({
            "date": d.date, "idea": d.idea, "note": d.note, "model": d.model, "cost": d.cost,
            "picks": d.picks.iter().map(|p| {
                let mut o = json!({ "title": p.title, "artist": p.artist, "year": p.year, "why": p.why, "source": p.source, "verdict": p.verdict as u8 });
                // Spotify's data is only kept for the set on screen.
                if i == 0 {
                    o["looked"] = p.looked.into();
                    if let Some(t) = &p.track { o["track"] = write_track(t) }
                }
                o
            }).collect::<Vec<_>>(),
        })).collect();
        json!({ "love": self.taste.love, "avoid": self.taste.avoid, "about": self.taste.about, "reach": self.taste.reach, "tries": [self.tries.0, self.tries.1], "days": days })
    }
    pub fn from_json(v: &Value) -> Book {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let list = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
        Book {
            taste: Taste { love: list(&v["love"]), avoid: list(&v["avoid"]), about: s(&v["about"]), reach: (v["reach"].as_u64().unwrap_or(1) as usize).min(2) },
            tries: (s(&v["tries"][0]), v["tries"][1].as_u64().unwrap_or(0) as u32),
            days: v["days"].as_array().map(|a| a.iter().map(|d| Day {
                date: s(&d["date"]), idea: s(&d["idea"]), note: s(&d["note"]), model: s(&d["model"]), cost: d["cost"].as_f64().unwrap_or(0.0),
                picks: d["picks"].as_array().map(|a| a.iter().map(|p| Pick {
                    title: s(&p["title"]), artist: s(&p["artist"]), year: p["year"].as_u64().unwrap_or(0) as u32, why: s(&p["why"]), source: s(&p["source"]),
                    verdict: match p["verdict"].as_u64() { Some(1) => Verdict::Loved, Some(2) => Verdict::No, Some(3) => Verdict::Known, _ => Verdict::None },
                    track: read_track(&p["track"]), looked: p["looked"].as_bool().unwrap_or(false),
                }).collect()).unwrap_or_default(),
            }).collect()).unwrap_or_default(),
        }
    }
    pub fn load() -> Book {
        let v = if cfg!(test) { None } else { std::fs::read(config::dir().join("picks.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()) };
        Book::from_json(&v.unwrap_or(Value::Null))
    }
    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let tmp = config::dir().join("picks.tmp");
        if std::fs::write(&tmp, self.to_json().to_string()).is_ok() {
            let _ = std::fs::rename(tmp, config::dir().join("picks.json"));
        }
    }
    pub fn add(&mut self, d: Day) {
        self.days.insert(0, d);
        self.days.truncate(90);
    }
    /// Today's set, or nothing if the newest one is from another day.
    pub fn today(&self) -> Option<&Day> {
        self.days.first().filter(|d| d.date == today())
    }
}

// ---- dates ----

/// Gregorian date from days since 1970 (Howard Hinnant's algorithm).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}
fn days(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) as i64 + 2) / 5 + d as i64 - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
/// The local date, with days turning over at 4 a.m. so a late night stays one day.
pub fn today() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let (y, m, d) = civil(days(t.wYear as i64, t.wMonth as u32, t.wDay as u32) - (t.wHour < 4) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}
/// "Monday 28 December", with the year when asked for.
pub fn spoken(date: &str, year: bool) -> String {
    const M: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    const W: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
    let p: Vec<i64> = date.split('-').filter_map(|s| s.parse().ok()).collect();
    let &[y, m @ 1..=12, d] = p.as_slice() else { return date.into() };
    let w = W[days(y, m as u32, d as u32).rem_euclid(7) as usize];
    format!("{w} {d} {}{}", M[m as usize - 1], if year { format!(" {y}") } else { String::new() })
}

// ---- what Claude is asked ----

const SYSTEM: &str = "\
You choose music for one person, once a day. They read your picks inside Dashify, their music player, and decide from your words what to play first.

Everything you know about them is in their message: music they love, things to avoid, their own description, and what they thought of your earlier picks. Don't guess at anything else about them.

How to choose:
- Work out what the music they love has in common beyond genre: voice, harmony, rhythm, production, mood, lyrics, scene, era. Choose songs that share those qualities, including ones from places and decades that a popularity-based recommender would never reach.
- Their verdicts are the best evidence you have. Follow the pattern the loved and rejected songs show, rather than reacting to single songs.
- Give the set one idea that ties it together, and make it a different idea from recent days.
- Pick one song per artist. Skip the artists they already named, unless the song came out in the last few weeks.
- Search the web for releases from the last few weeks that fit this person, and include two to four when good ones exist. Also search when you are unsure that a title, artist or date is right.
- Choose only released songs. Give the exact title and main artist as streaming services list them, because the app looks each song up by those two fields and drops any it can't find.
- Never repeat a song from the list of earlier suggestions.

Choose 10 songs, in the order they should be played.

What to write:
- idea: the set's idea as a short title of at most 8 words.
- note: one or two sentences to the listener on what connects the set, at most 35 words.
- why, for each song: one or two sentences to the listener, at most 32 words. Name something specific to listen for and what in their taste it answers. Describe the sound and leave out praise.
- year: the year the song came out.
- source: the address of the page you found it on if it came from a search, otherwise an empty string.";

fn schema() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "type": "object", "additionalProperties": false, "required": ["idea", "note", "picks"],
        "properties": {
            "idea": text, "note": text,
            "picks": { "type": "array", "items": {
                "type": "object", "additionalProperties": false, "required": ["title", "artist", "year", "why", "source"],
                "properties": { "title": text, "artist": text, "year": { "type": "integer" }, "why": text, "source": text },
            } },
        },
    })
}

/// The request in the listener's voice. Built from `Book`, which holds nothing learned from Spotify except
/// `Pick::track`, and that is never read here.
pub fn brief(b: &Book, date: &str) -> String {
    let name = |p: &Pick| format!("{} by {}", p.title, p.artist);
    let mut s = format!("Today is {}.\n", spoken(date, true));
    let mut part = |label: &str, v: String| if !v.is_empty() { s += &format!("\n{label}\n{v}\n") };
    let t = &b.taste;
    part("Music I love:", t.love.join("\n"));
    part("Please avoid:", t.avoid.join("\n"));
    part("In my own words:", t.about.trim().into());
    part("How far to go:", ["Stay close to what I love.", "Mix the familiar with a few surprises.", "Take me somewhere I wouldn't find myself."][t.reach.min(2)].into());
    let judged = |v: Verdict| b.days.iter().flat_map(|d| &d.picks).filter(|p| p.verdict == v).take(60).map(name).collect::<Vec<_>>().join("\n");
    part("Earlier picks I loved:", judged(Verdict::Loved));
    part("Earlier picks that weren't for me:", judged(Verdict::No));
    part("Earlier picks I already knew:", judged(Verdict::Known));
    part("Ideas from recent days:", b.days.iter().take(10).map(|d| d.idea.clone()).filter(|i| !i.is_empty()).collect::<Vec<_>>().join("\n"));
    part("Everything you have suggested before:", b.days.iter().flat_map(|d| &d.picks).take(500).map(name).collect::<Vec<_>>().join("\n"));
    s + "\nChoose today's songs for me."
}

// ---- the API ----

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    Key,
    Billing,
    Denied,
    Busy,
    Offline,
    Refused,
    Garbled,
    Other(u16),
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fault::Key => write!(f, "Claude doesn't accept this API key. Check it, or create a new one."),
            Fault::Billing => write!(f, "Your Claude account has a billing problem, such as no credit left. Check it in the Claude Console."),
            Fault::Denied => write!(f, "This API key isn't allowed to use that model. Pick another model or key in Settings."),
            Fault::Busy => write!(f, "Claude is busy right now. Try again in a few minutes."),
            Fault::Offline => write!(f, "Can't reach Claude. Check your connection."),
            Fault::Refused => write!(f, "Claude declined this request. Try rewording what you wrote about your taste."),
            Fault::Garbled => write!(f, "Claude's answer came back incomplete. Try again."),
            Fault::Other(c) => write!(f, "Claude's API returned an error ({c}). Try again later."),
        }
    }
}

pub struct Client {
    agent: ureq::Agent,
    base: String,
    /// Pause before trying a busy server again.
    pub patience: Duration,
}
impl Default for Client {
    fn default() -> Self {
        Client::new(API)
    }
}
impl Client {
    pub fn new(base: &str) -> Self {
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        // Searching and choosing takes minutes, so this client waits far longer than Spotify's.
        let agent = ureq::Agent::config_builder().tls_config(tls).http_status_as_error(false).user_agent("Dashify/0.1")
            .timeout_connect(Some(Duration::from_secs(10))).timeout_global(Some(Duration::from_secs(600))).build().new_agent();
        Client { agent, base: base.into(), patience: Duration::from_secs(8) }
    }
    fn send(&self, key: &str, path: &str, body: Option<&Value>) -> Result<Value, Fault> {
        for attempt in 0.. {
            let url = format!("{}{path}", self.base);
            let sent = match body {
                Some(b) => self.agent.post(url).header("x-api-key", key).header("anthropic-version", "2026-10-21").header("content-type", "application/json")
                    .header("anthropic-beta", "server-side-fallback-2026-07-01").send(b.to_string()),
                None => self.agent.get(url).header("x-api-key", key).header("anthropic-version", "2026-10-21").call(),
            };
            let mut r = sent.map_err(|_| Fault::Offline)?;
            let code = r.status().as_u16();
            let wait = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            let text = r.body_mut().with_config().limit(32 << 20).read_to_string().map_err(|_| Fault::Offline)?;
            return match code {
                200 => serde_json::from_str(&text).map_err(|_| Fault::Garbled),
                401 => Err(Fault::Key),
                402 => Err(Fault::Billing),
                403 | 404 => Err(Fault::Denied),
                429 | 500 | 503 | 504 | 529 if attempt < 2 && wait.is_none_or(|w| w <= 60) => {
                    std::thread::sleep(wait.map(Duration::from_secs).unwrap_or(self.patience * (attempt * 2 + 1)));
                    continue;
                }
                429 | 503 | 529 => Err(Fault::Busy),
                c => Err(Fault::Other(c)),
            };
        }
        unreachable!()
    }
    /// Asks for the model list, which costs nothing, to see whether a key works.
    pub fn check(&self, key: &str) -> Result<(), Fault> {
        self.send(key, "/v1/models?limit=1", None).map(|_| ())
    }

    /// One day's set. Blocks for as long as Claude searches and thinks.
    pub fn choose(&self, key: &str, model: &Model, book: &Book, date: &str) -> Result<Day, Fault> {
        let first = json!({ "role": "user", "content": brief(book, date) });
        let mut talk = vec![first.clone()];
        let (mut search, mut again, mut cost) = (true, true, 0.0);
        let mut container = Value::Null;
        for turn in 0..10 {
            let mut body = json!({
                "model": model.id, "max_tokens": 16_000, "system": SYSTEM, "messages": talk,
                "output_config": { "effort": "medium", "format": { "type": "json_schema", "schema": schema() } },
            });
            if model.fallback {
                body["fallbacks"] = "default".into();
            }
            if search {
                body["tools"] = json!([{ "type": "web_search_20260318", "name": "web_search", "max_uses": 6, "response_inclusion": "excluded" }]);
            }
            if container.is_string() {
                body["container"] = container.clone();
            }
            let v = match self.send(key, "/v1/messages", Some(&body)) {
                // An organization can switch web search off, which fails the whole request; Claude still knows plenty without it.
                Err(Fault::Other(400)) if search && turn == 0 => { search = false; continue }
                r => r?,
            };
            cost += price(model, &v["usage"]);
            match v["stop_reason"].as_str() {
                // A long search turn comes back in parts; returning a part unchanged continues it.
                Some("pause_turn") => {
                    talk.push(json!({ "role": "assistant", "content": v["content"] }));
                    if v["container"]["id"].is_string() { container = v["container"]["id"].clone() }
                }
                Some("end_turn") => {
                    let mut d = read(&v, book).ok_or(Fault::Garbled)?;
                    (d.date, d.cost) = (date.into(), cost);
                    return Ok(d);
                }
                Some("refusal") => return Err(Fault::Refused),
                Some("schema_enforcement_failed") if again => (again, talk, container) = (false, vec![first.clone()], Value::Null),
                _ => return Err(Fault::Garbled),
            }
        }
        Err(Fault::Garbled)
    }
}

fn price(m: &Model, u: &Value) -> f64 {
    let n = |v: &Value| v.as_f64().unwrap_or(0.0);
    let input = n(&u["input_tokens"]) + 1.25 * n(&u["cache_creation_input_tokens"]) + 0.1 * n(&u["cache_read_input_tokens"]);
    (input * m.price.0 + n(&u["output_tokens"]) * m.price.1) / 1e6 + 0.01 * n(&u["server_tool_use"]["web_search_requests"])
}
/// Two songs are the same if their letters and digits are.
fn fold(p: &Pick) -> String {
    format!("{}|{}", p.title, p.artist).to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == '|').collect()
}
fn read(v: &Value, book: &Book) -> Option<Day> {
    // With server tools the JSON is in the last text block.
    let text = v["content"].as_array()?.iter().rev().find_map(|b| (b["type"] == "text").then(|| b["text"].as_str())?)?;
    let j: Value = serde_json::from_str(text.trim()).ok()?;
    let s = |v: &Value, n: usize| v.as_str().unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(n).collect::<String>();
    let mut seen: std::collections::HashSet<String> = book.days.iter().flat_map(|d| &d.picks).map(fold).collect();
    let picks: Vec<Pick> = j["picks"].as_array()?.iter().map(|p| Pick {
        title: s(&p["title"], 200), artist: s(&p["artist"], 200), year: p["year"].as_u64().unwrap_or(0) as u32, why: s(&p["why"], 400),
        source: Some(s(&p["source"], 600)).filter(|u| u.starts_with("https://") || u.starts_with("http://")).unwrap_or_default(), ..Default::default()
    }).filter(|p| !p.title.is_empty() && !p.artist.is_empty() && seen.insert(fold(p))).take(12).collect();
    let id = v["model"].as_str().unwrap_or("");
    let model = MODELS.iter().find(|m| id.starts_with(m.id)).map(|m| m.name.to_string()).unwrap_or(id.into());
    (!picks.is_empty()).then(|| Day { idea: s(&j["idea"], 120), note: s(&j["note"], 400), picks, model, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_round_trip() {
        for z in [-719_468, -1, 0, 59, 11_016, 20_815, 40_000] {
            let (y, m, d) = civil(z);
            assert_eq!(days(y, m, d), z);
        }
        assert_eq!((civil(0), civil(11_016)), ((1970, 1, 1), (2000, 2, 29)));
        assert_eq!(spoken("2026-12-28", true), "Monday 28 December 2026");
        assert_eq!(spoken("2027-01-01", false), "Friday 1 January");
        assert_eq!(spoken("soon", false), "soon");
    }
    #[test]
    fn the_book_survives_saving() {
        let t = Track { uri: "spotify:track:1".into(), name: "N".into(), artists: vec![Link { name: "A".into(), id: "a".into() }], ms: 5, ..Default::default() };
        let p = |v, t: Option<Track>| Pick { title: "T".into(), artist: "A".into(), year: 1999, why: "w".into(), source: "https://x".into(), verdict: v, looked: t.is_some(), track: t };
        let d = |v, t| Day { date: "2026-12-28".into(), idea: "i".into(), note: "n".into(), picks: vec![p(v, t)], model: "Opus 5.6".into(), cost: 0.25 };
        let mut b = Book { taste: Taste { love: vec!["x".into()], avoid: vec!["y".into()], about: "z".into(), reach: 2 }, days: vec![d(Verdict::Loved, Some(t.clone())), d(Verdict::Known, Some(t))], tries: ("2026-12-28".into(), 1) };
        let back = Book::from_json(&b.to_json());
        (b.days[1].picks[0].track, b.days[1].picks[0].looked) = (None, false);
        assert_eq!(back, b, "Spotify's data is kept for the newest set only");
        assert_eq!(Book::from_json(&Value::Null).taste.reach, 1);
    }
}
