//! Runs Spotify Soloist, Spotify's official headless player, as a child process and talks to its
//! local WebSocket. The user downloads Soloist from Spotify and gives it their own API key. This app
//! never bundles the player, and hands the key over without keeping a copy.
use crate::model::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, Weak, mpsc::{Receiver, Sender, TryRecvError, channel}};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};

pub const NAME: &str = "Dashify";
pub const DOWNLOAD: &str = "https://developer.spotify.com/personal/documentation/soloist/reference/downloads-and-updates";
pub const ANNOUNCED: usize = 10;
pub const KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";
const NO_WINDOW: u32 = 0x0800_0000;

/// Why the player stopped, when all it lacks is a key.
pub const NO_KEY: &str = "Soloist needs its API key.";

pub enum Status {
    /// Soloist took the new API key, or said why not. The player starts either way.
    Key(Result<(), String>),
    Running(u32),
    Heard(Vec<Heard>),
    Stopped(String),
}

pub struct Soloist {
    tx: Sender<Value>,
    /// Tells the thread that nobody wants this player any more.
    _held: Arc<()>,
}
/// Soloist locks its folder while it runs, so a new one waits here until the last is gone.
static TURN: Mutex<()> = Mutex::new(());

pub fn data_dir() -> PathBuf {
    crate::config::dir().join("soloist")
}

/// Finds an already-extracted copy in the obvious places.
pub fn locate(saved: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    let mut c = vec![PathBuf::from(saved)];
    for base in [home.join("Downloads"), home.join("Desktop"), crate::config::dir()] {
        for sub in ["", "soloist", "soloist_release_windows_x86_64", "soloist_release_windows_x86_64/soloist"] {
            c.push(base.join(sub).join("soloist.exe"));
        }
    }
    c.into_iter().find(|p| p.is_absolute() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("soloist.exe")) && p.is_file())
}

/// What is wrong with a pasted key, as far as anyone can tell without Spotify.
pub fn check_key(key: &str, client_id: &str) -> Result<(), &'static str> {
    if key.is_empty() {
        Err("Paste your Soloist API key first.")
    } else if key == client_id {
        Err("That's your app's Client ID. The Soloist API key is a different one, on its own page.")
    } else if key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        Err("A key has no spaces or special characters. Copy it again from Spotify's page.")
    } else { Ok(()) }
}
/// Gives Soloist its key. The key goes through a pipe: a command line is visible to other programs.
pub fn save_key(exe: &Path, dir: &Path, key: &str) -> Result<(), String> {
    let _ = std::fs::create_dir_all(dir);
    let t0 = Instant::now();
    loop {
        let mut c = Command::new(exe).arg("setup-api-key").arg("--data-dir").arg(dir)
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).creation_flags(NO_WINDOW).spawn()
            .map_err(|e| format!("Soloist didn't start: {e}"))?;
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(format!("{key}\n").as_bytes());
        }
        let o = c.wait_with_output().map_err(|e| format!("Soloist didn't answer: {e}"))?;
        if o.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        if !said.contains("lock") {
            return Err(complaint(&said).unwrap_or("Soloist didn't accept the key.".into()));
        }
        if t0.elapsed() > Duration::from_secs(5) {
            return Err("Another copy of Dashify or Soloist is open. Close it, then save the key again.".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}
/// The last thing Soloist complained about, in its own words.
fn complaint(said: &str) -> Option<String> {
    said.lines().rev().find_map(|l| l.trim().strip_prefix("Error: ")).map(|l| format!("Soloist says: {}", mask(l)))
}

impl Soloist {
    /// Starts the player, after giving it a new `key` if there is one.
    pub fn start(exe: PathBuf, volume: u8, key: Option<String>, on: impl Fn(Status) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let held = Arc::new(());
        let wanted = Arc::downgrade(&held);
        std::thread::Builder::new().name("soloist".into()).spawn(move || {
            let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(k) = key {
                on(Status::Key(save_key(&exe, &data_dir(), &k)));
            }
            if wanted.strong_count() > 0 {
                let r = supervise(&exe, volume, &rx, &wanted, &on);
                on(Status::Stopped(r));
            }
        }).expect("soloist thread");
        Soloist { tx, _held: held }
    }
    /// Talks to a player that is already listening, for tests.
    #[cfg(test)]
    pub fn attach(port: u16, on: impl Fn(Status) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let r = converse(port, &rx, &on, || None).unwrap_or_else(|e| e.to_string());
            on(Status::Stopped(r));
        });
        Soloist { tx, _held: Arc::default() }
    }
    fn cmd(&self, name: &str, extra: Value) {
        let mut v = json!({ "type": "command", "command": name });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        let _ = self.tx.send(v);
    }
    pub fn play(&self) { self.cmd("play", json!({})) }
    pub fn play_uri(&self, uri: &str) { self.cmd("play", json!({ "uri": uri })) }
    pub fn pause(&self) { self.cmd("pause", json!({})) }
    pub fn next(&self) { self.cmd("skip_next", json!({})) }
    pub fn prev(&self) { self.cmd("skip_prev", json!({})) }
    pub fn seek(&self, ms: u64) { self.cmd("seek", json!({ "position_ms": ms })) }
    pub fn volume(&self, v: u8) { self.cmd("set_volume", json!({ "volume": v.min(100) })) }
    pub fn shuffle(&self, on: bool) { self.cmd("set_shuffle", json!({ "enabled": on })) }
    /// Soloist only announces the next `ANNOUNCED` songs by itself. This asks for all it knows.
    pub fn queue(&self) { self.cmd("get_queue", json!({})) }
    pub fn enqueue(&self, uri: &str) { self.cmd("add_to_queue", json!({ "uri": uri })) }
    pub fn repeat(&self, r: Repeat) {
        // The order matters: Soloist wants the other flag cleared first.
        let (a, av, b, bv) = match r {
            Repeat::Off => ("set_repeat_track", false, "set_repeat_context", false),
            Repeat::Context => ("set_repeat_track", false, "set_repeat_context", true),
            Repeat::Track => ("set_repeat_context", false, "set_repeat_track", true),
        };
        self.cmd(a, json!({ "enabled": av }));
        self.cmd(b, json!({ "enabled": bv }));
    }
}

/// Soloist explains failed logins only in its console output, so the latest run's is kept next to its data.
pub fn log_file() -> PathBuf {
    data_dir().join("player.log")
}
/// Hides anything long enough to be a key or token.
pub fn mask(line: &str) -> String {
    let (mut out, mut run) = (String::new(), String::new());
    let end = |run: &mut String, out: &mut String| {
        out.push_str(if run.len() >= 32 { "<hidden>" } else { run });
        run.clear();
    };
    for c in line.chars() {
        if c.is_ascii_alphanumeric() || "_-+/=.".contains(c) { run.push(c) } else {
            end(&mut run, &mut out);
            out.push(c);
        }
    }
    end(&mut run, &mut out);
    out
}
fn keep_log(from: impl Read + Send + 'static, to: Arc<Mutex<std::fs::File>>) {
    std::thread::spawn(move || {
        let (mut r, mut line) = (BufReader::new(from), vec![]);
        while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if let Ok(mut f) = to.lock() {
                // A long evening of music must not fill the disk.
                if f.metadata().is_ok_and(|m| m.len() > 1 << 20) {
                    use std::io::Seek;
                    let _ = f.set_len(0).and_then(|_| f.rewind());
                }
                let _ = writeln!(f, "{}", mask(String::from_utf8_lossy(&line).trim_end()));
            }
            line.clear();
        }
    });
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn supervise(exe: &Path, volume: u8, rx: &Receiver<Value>, wanted: &Weak<()>, on: &impl Fn(Status)) -> String {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    for f in ["ws.port", "ws.addr"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let child = Command::new(exe)
        // A test's player must not turn up in the device list as the real one.
        .args(["--device-name", if cfg!(test) { "Dashify test" } else { NAME }, "--integrator-name", "dashify", "--ws", "127.0.0.1:0", "--initial-volume", &volume.to_string()])
        .arg("--data-dir").arg(&dir).arg("--cache-dir").arg(dir.join("cache")).args(["--cache-size", "512"])
        .arg("--verbose").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(NO_WINDOW).spawn();
    let mut g = match child {
        Ok(c) => Guard(c),
        Err(e) => return format!("Soloist didn't start: {e}"),
    };
    crate::config::tie_to_us(&g.0);
    // The pipes are always drained, even without a file: a full one would stop the player.
    if let Ok(f) = std::fs::File::create(log_file()).or_else(|_| std::fs::OpenOptions::new().write(true).open("NUL")) {
        let f = Arc::new(Mutex::new(f));
        if let Some(o) = g.0.stdout.take() { keep_log(o, f.clone()) }
        if let Some(e) = g.0.stderr.take() { keep_log(e, f) }
    }
    on(Status::Running(g.0.id()));
    let t0 = Instant::now();
    let port = loop {
        if let Ok(Some(st)) = g.0.try_wait() {
            return exit_reason(st.code());
        }
        if let Some(p) = std::fs::read_to_string(dir.join("ws.port")).ok().and_then(|s| s.trim().parse::<u16>().ok()) {
            break p;
        }
        if wanted.strong_count() == 0 {
            return "Soloist closed".into();
        }
        if t0.elapsed() > Duration::from_secs(20) {
            return "Soloist started but never opened its control port".into();
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    match converse(port, rx, on, || g.0.try_wait().ok().flatten().map(|s| exit_reason(s.code()))) {
        Ok(why) => why,
        Err(e) => format!("Lost contact with Soloist: {e}"),
    }
}

fn exit_reason(code: Option<i32>) -> String {
    match code {
        Some(10) => "This copy of Soloist has expired (builds last 90 days). Download the current one.".into(),
        Some(0) => "Soloist closed".into(),
        _ => {
            // Its last words may still be on their way into the log.
            std::thread::sleep(Duration::from_millis(200));
            let said = std::fs::read_to_string(log_file()).unwrap_or_default();
            if said.contains("API key setup is incomplete") { NO_KEY.into() } else { complaint(&said).unwrap_or("Soloist closed unexpectedly.".into()) }
        }
    }
}

/// A connection that can be read for a moment at a time. The socket's own read timeout isn't safe for
/// that: Windows may give up on a read just as data arrives, which loses it, breaks the connection
/// or even writes to memory that is no longer the reader's. So this looks first, and reads what is there.
pub struct Line {
    s: TcpStream,
    /// How long to wait for something, or without a limit.
    pub wait: Option<Duration>,
}
impl Line {
    pub fn new(s: TcpStream) -> Self {
        Line { s, wait: None }
    }
}
impl Read for Line {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if let Some(t) = self.wait && !crate::win::readable(&self.s, t) { return Err(std::io::ErrorKind::WouldBlock.into()) }
        self.s.read(b)
    }
}
impl Write for Line {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.s.write(b) }
    fn flush(&mut self) -> std::io::Result<()> { self.s.flush() }
}

/// Relays commands and events until our side hangs up or the process ends.
pub fn converse(port: u16, rx: &Receiver<Value>, on: &impl Fn(Status), mut ended: impl FnMut() -> Option<String>) -> Result<String, Box<dyn std::error::Error>> {
    let s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_nodelay(true)?;
    let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}/"), Line::new(s))?;
    ws.get_mut().wait = Some(Duration::from_millis(25));
    let send = |ws: &mut WebSocket<Line>, v: Value| ws.send(Message::text(v.to_string()));
    send(&mut ws, json!({ "type": "command", "command": "get_state" }))?;
    let mut checked = Instant::now();
    loop {
        loop {
            match rx.try_recv() {
                Ok(v) => send(&mut ws, v)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return Ok("Soloist closed".into());
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    if v["type"] == "error" {
                        crate::log!("soloist: {}", v["message"].as_str().unwrap_or("?"));
                    }
                    let h = hear(&v);
                    if !h.is_empty() {
                        on(Status::Heard(h));
                    }
                }
            }
            Ok(Message::Close(_)) => return Ok(ended().unwrap_or("Soloist closed the connection".into())),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return ended().map(Ok).unwrap_or(Err(e.into())),
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if let Some(why) = ended() {
                return Ok(why);
            }
        }
    }
}

fn name(e: &Value) -> String {
    e["decorations"]["identity"]["name"].as_str().unwrap_or("").into()
}
fn id(e: &Value) -> String {
    e["uri"].as_str().unwrap_or("").rsplit(':').next().unwrap_or("").into()
}
fn cover(e: &Value, order: &[&str]) -> String {
    let c = e["decorations"]["visual_identity"]["cover"].as_array().cloned().unwrap_or_default();
    order.iter().find_map(|s| c.iter().find(|i| i["size"] == **s)).or(c.first()).and_then(|i| i["url"].as_str()).unwrap_or("").into()
}
fn track(e: &Value) -> Option<Track> {
    let uri = e["uri"].as_str().filter(|u| !u.is_empty())?;
    let d = &e["decorations"];
    let parent = &d["parent"]["entity"];
    let from = if d["visual_identity"]["cover"].as_array().is_some_and(|a| !a.is_empty()) { e } else { parent };
    Some(Track {
        uri: uri.into(), name: name(e),
        artists: d["creators"].as_array().into_iter().flatten().map(|c| Link { name: name(&c["entity"]), id: id(&c["entity"]) }).collect(),
        // An episode's parent is its show, which has no album page to open.
        album: Link { name: name(parent), id: if parent["uri"].as_str().is_some_and(|u| u.contains(":album:")) { id(parent) } else { String::new() } },
        thumb: cover(from, &["small", "default", "large"]), cover: cover(from, &["xlarge", "large", "default"]),
        ms: d["playback"]["duration_ms"].as_f64().unwrap_or(0.0) as u32,
        explicit: d["playback"]["content_ratings"].as_array().is_some_and(|r| r.iter().any(|x| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case("explicit")))),
        local: false,
    })
}
fn position(p: &Value) -> Option<Heard> {
    let ms = p["position_ms"].as_f64()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis() as f64;
    // Paused positions do not age.
    let age = if p["speed"].as_f64().unwrap_or(1.0) > 0.0 { (now - p["timestamp_ms"].as_f64().unwrap_or(now)).clamp(0.0, 3.6e6) } else { 0.0 };
    Some(Heard::At { ms: ms.max(0.0) as u64, age: age as u64 })
}
fn options(o: &Value, out: &mut Vec<Heard>) {
    if let Some(s) = o["shuffle"].as_bool() {
        out.push(Heard::Shuffle(s));
    }
    if let Some(r) = o["repeat"].as_str() {
        out.push(Heard::Repeat(match r { "track" => Repeat::Track, "context" => Repeat::Context, _ => Repeat::Off }));
    }
}
fn quality(q: &Value) -> Option<Heard> {
    let bits = q["source_bit_depth"].as_u64();
    Some(Heard::Quality(match q["tier"].as_str()? {
        "lossless" => bits.map(|b| format!("Lossless {b}-bit")).unwrap_or("Lossless".into()),
        "very_high" => "Very high".into(),
        "high" => "High".into(),
        "normal" => "Normal".into(),
        "low" => "Low".into(),
        _ => String::new(),
    }))
}

/// Translates one Soloist event into player changes.
pub fn hear(v: &Value) -> Vec<Heard> {
    let mut o = vec![];
    let playing = |s: &Value| matches!(s.as_str(), Some("playing" | "buffering"));
    match v["type"].as_str().unwrap_or("") {
        "auth_state" => o.push(Heard::Device {
            name: v["device_name"].as_str().unwrap_or(NAME).into(), active: v["is_active"].as_bool().unwrap_or(false), ready: v["logged_in"].as_bool().unwrap_or(false),
        }),
        "device_changed" => o.push(Heard::Device { name: v["device_name"].as_str().unwrap_or(NAME).into(), active: v["is_active"].as_bool().unwrap_or(false), ready: true }),
        "playback_state" => {
            o.extend(track(&v["item"]).map(Heard::Track));
            o.push(Heard::Playing(playing(&v["status"])));
            o.extend(position(&v["position"]));
            o.extend(v["volume"].as_f64().map(|n| Heard::Volume(n.clamp(0.0, 100.0) as u8)));
            options(&v["options"], &mut o);
            o.extend(quality(&v["audio_quality"]));
            o.extend(v["context"]["uri"].as_str().map(|u| Heard::Context(u.into())));
        }
        "track_changed" => o.extend(track(&v["item"]).map(Heard::Track)),
        "playback_changed" => o.push(Heard::Playing(playing(&v["status"]))),
        "position_sync" => o.extend(position(&v["position"])),
        "volume_changed" => o.extend(v["volume"].as_f64().map(|n| Heard::Volume(n.clamp(0.0, 100.0) as u8))),
        "options_changed" => options(&v["options"], &mut o),
        "context_changed" => o.extend(v["context"]["uri"].as_str().map(|u| Heard::Context(u.into()))),
        "error" => o.extend(v["message"].as_str().map(|m| Heard::Refused(m.into()))),
        "queue_changed" => {
            let up = || v["upcoming"].as_array().into_iter().flatten().filter_map(|q| track(&q["item"]).map(|t| (t, q["source"] == "queue")));
            o.push(Heard::Queue(up().map(|q| q.0).collect(), up().take_while(|q| q.1).count()));
        }
        _ => {}
    }
    o
}
