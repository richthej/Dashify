//! Everything the app knows and does, without a pixel: account, library, playback engines.
//! Network work runs on small thread pools; results come back as `Msg`s on the UI thread.
mod lists;
mod next;
pub use next::addable;
use crate::audio::{Tap, synth::Synth};
use crate::claude::{self, Book, Day, Fault, Taste, Verdict};
use crate::config::Config;
use crate::media::Button;
use crate::model::*;
use crate::palette::Palette;
use crate::run::{Run, Step};
use crate::spotify::{api::{ApiError, Http, Res}, auth, soloist::{self, Soloist, Status}};
use crate::{demo, win};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Debug)]
pub enum View {
    Welcome,
    Home,
    Liked,
    Albums,
    Artists,
    Picks,
    Detail(Kind, String),
    Search,
    Settings,
}
/// What can be done with one song.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub t: Track,
    pub at: (f32, f32),
    pub page: Sheet,
    /// The song was picked in the queue, at this place.
    pub queue: Option<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sheet {
    All,
    Artists,
    Share,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Pop {
    Viz,
    Queue,
    Devices,
    Menu(Box<Menu>),
    /// Your playlists, to put a song into or take it out of.
    AddTo(Box<Track>, (f32, f32)),
}
#[derive(Clone, Debug)]
pub enum Act {
    Go(View),
    Back,
    Play { tracks: Vec<Track>, at: usize, context: Option<String> },
    /// All of Liked Songs or one genre of it, including what isn't loaded yet.
    PlayLiked { genre: Option<usize>, first: Option<String>, mix: bool },
    /// Skip ahead in the queue.
    Jump(usize),
    /// Moves a song of the queue to the top.
    Rise(usize),
    /// Takes a song out of the queue.
    Unqueue(usize),
    /// Shows a song in Spotify's own app, or on its website.
    InSpotify(String),
    PlayCard(Card),
    Toggle,
    Next,
    Prev,
    Seek(u32),
    Volume(u8, bool),
    Shuffle,
    Repeat,
    Heart(String, Option<Track>),
    Enqueue(Track),
    Viz(usize),
    Immersive(bool),
    Open(Pop),
    Close,
    Device(Device),
    More(View),
    /// The next page of the sidebar's playlists.
    MorePlaylists,
    Retry(View),
    Query(String),
    SignIn(String),
    CancelSignIn,
    SignOut,
    Demo,
    PickSoloist,
    StartSoloist,
    /// Show or put away the box for Soloist's API key.
    AskSoloKey(bool),
    SoloKey(String),
    UseSoloist(bool),
    Fps(u32),
    Quality(usize),
    Frost(f32),
    Url(String),
    Copy(String, &'static str),
    /// The home page in its new order.
    Arrange(Vec<Module>),
    /// Puts a playlist, album or artist on the home page, or takes it off.
    Pin(Kind, String),
    ClaudeKey(String),
    ForgetKey,
    ClaudeModel(usize),
    Daily(bool),
    Taste(Taste),
    NewPicks,
    Judge { day: usize, pick: usize, verdict: Verdict },
    /// Find out which songs a playlist has.
    Look(String),
    /// Put a song into a playlist, or take it out.
    Put { list: String, track: Box<Track>, on: bool },
    MakeList(String, Box<Track>),
    /// Put back the song that was just taken out.
    Undo,
    /// Ask Spotify for leave to change playlists.
    Leave,
    NoLeave,
}

#[derive(Clone, Debug)]
pub struct Feed<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
    pub total: u32,
    pub busy: bool,
    pub loaded: bool,
    pub error: Option<String>,
}
impl<T> Default for Feed<T> {
    fn default() -> Self {
        Feed { items: vec![], next: None, total: 0, busy: false, loaded: false, error: None }
    }
}
impl<T> Feed<T> {
    pub fn full(items: Vec<T>) -> Self {
        Feed { total: items.len() as u32, items, loaded: true, ..Default::default() }
    }
    fn land(&mut self, r: Res<Page<T>>) -> Option<ApiError> {
        (self.busy, self.loaded) = (false, true);
        match r {
            Ok(p) => {
                self.items.extend(p.items);
                (self.next, self.total, self.error) = (p.next, p.total.max(self.items.len() as u32), None);
                None
            }
            Err(e) => {
                self.error = Some(e.to_string());
                Some(e)
            }
        }
    }
    /// Offset of the page to ask for next, or `None` when busy or complete.
    fn want(&mut self) -> Option<String> {
        if self.busy || self.error.is_some() {
            return None;
        }
        let at = if self.loaded { self.next.clone()? } else { String::new() };
        self.busy = true;
        Some(at)
    }
}
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub card: Option<Card>,
    pub tracks: Feed<Track>,
    pub albums: Feed<Card>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Account {
    Out,
    /// Waiting for the browser.
    Waiting,
    In(Profile),
    Demo,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Solo {
    Off,
    Missing,
    Starting,
    /// Running, but not yet linked to the account from a Spotify app on the network.
    Pair,
    Ready,
    Failed(String),
}

/// How long a song waits for this PC to be linked. After that, starting it would be a surprise.
const WANT_FOR: Duration = Duration::from_secs(600);

/// Something to play as soon as this PC is linked to the account.
enum Want {
    Tracks(Vec<Track>, usize, Option<String>),
    /// Liked Songs, or a genre of it, from a certain song.
    Liked(Option<usize>, Option<String>),
    Card(Card),
}
struct Turn(Arc<(Mutex<()>, AtomicU64)>, u64);
impl Turn {
    /// `None` when something newer was asked for meanwhile.
    fn wait(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        let g = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        (self.0.1.load(Ordering::Relaxed) == self.1).then_some(g)
    }
}
struct Gather {
    genre: Option<usize>,
    /// The songs to start with are on their way.
    lucky: bool,
}

enum Engine {
    None,
    Demo(Synth),
    Soloist { s: Soloist, pid: u32 },
    Connect,
}

enum Msg {
    Held(String, Res<Option<HashSet<String>>>),
    Put { list: String, track: Box<Track>, on: bool, at: Option<usize>, r: Res<lists::Put> },
    Made(Box<Track>, Res<(Card, Option<ApiError>)>),
    Granted(Res<auth::Tokens>),
    Tokens(Res<auth::Tokens>),
    Me(Res<Profile>),
    Liked(Res<Page<Track>>),
    Albums(Res<Page<Card>>),
    Artists(Res<Page<Card>>),
    Playlists(Res<Page<Card>>),
    Recent(Res<Vec<Track>>),
    TopTracks(Res<Vec<Track>>),
    TopArtists(Res<Vec<Card>>),
    Card(Kind, String, Res<Card>),
    Items(Kind, String, Res<Page<Track>>),
    ArtistAlbums(String, Res<Page<Card>>),
    Found(String, Res<Found>),
    Saved(Vec<String>, Res<Vec<bool>>),
    Kept(String, bool, Res<()>),
    Devices(Res<Vec<Device>>),
    Playback(u32, Res<Vec<Heard>>),
    Queue(u32, Res<Vec<Track>>),
    Skipped(Res<()>),
    /// Spotify has this song in its queue, or refused it.
    Passed(String, Res<()>),
    Played(Res<()>, Option<String>),
    Did(Res<()>),
    Image(String, Option<Vec<u8>>),
    Art(String, Option<(Vec<u8>, Palette)>),
    Soloist(u32, Status),
    Media(Button),
    ClaudeKey(String, std::result::Result<(), Fault>),
    Picked(std::result::Result<Day, Fault>),
    Matched(String, String, Res<Option<Track>>),
    Lucky(Res<Vec<Track>>),
    /// The answer to songs that follow the one already playing.
    Carried(Res<()>),
}

type Job = Box<dyn FnOnce() + Send>;
struct Pool(Sender<Job>);
impl Pool {
    fn new(n: usize, name: &str) -> Self {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..n {
            let rx = rx.clone();
            std::thread::Builder::new().name(name.into()).stack_size(512 << 10).spawn(move || {
                unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED); }
                loop {
                    let j = rx.lock().unwrap().recv();
                    match j { Ok(j) => j(), Err(_) => break }
                }
            }).expect("worker");
        }
        Pool(tx)
    }
    fn run(&self, f: impl FnOnce() + Send + 'static) {
        let _ = self.0.send(Box::new(f));
    }
}

pub struct App {
    pub cfg: Config,
    pub view: View,
    pub history: Vec<View>,
    pub pop: Option<Pop>,
    pub immersive: bool,
    pub account: Account,
    pub sign_in_error: Option<String>,
    cancel: Arc<AtomicBool>,

    pub liked: Feed<Track>,
    pub albums: Feed<Card>,
    pub artists: Feed<Card>,
    pub playlists: Feed<Card>,
    pub recent: Feed<Track>,
    pub top_tracks: Feed<Track>,
    pub top_artists: Feed<Card>,
    pub details: HashMap<(Kind, String), Detail>,
    pub saved: HashMap<String, bool>,
    pub query: String,
    pub found: Option<(String, Found)>,
    pub search_error: Option<String>,
    search_due: Option<Instant>,
    pub searching: bool,

    pub now: Option<Track>,
    pub playing: bool,
    clock: (f64, Instant),
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub queue: Vec<Track>,
    pub context: String,
    pub quality: String,
    pub device: String,
    pub devices: Vec<Device>,
    pub devices_busy: bool,
    /// When to look again while the list is open, so a Spotify app that was just started turns up.
    devices_at: Option<Instant>,
    pub solo: Solo,
    solo_gen: u32,
    engine: Engine,
    /// Soloist, still running, while the music plays on another device.
    parked: Option<Engine>,
    solo_active: bool,
    want: Option<(Want, Instant)>,
    /// When to act on Soloist having no account. A saved login takes a moment to come back.
    guide_at: Option<Instant>,
    /// An API key was just entered, so the next step should show by itself.
    keyed: bool,
    /// The box for a new Soloist key is open.
    pub rekey: bool,
    pub rekey_busy: bool,
    pub rekey_error: Option<String>,
    linked_at: Option<Instant>,
    /// Volume changes for remote devices wait until the wheel or slider settles.
    volume_due: Option<Instant>,
    /// The list that is playing, when Dashify keeps its order. Albums and playlists are Spotify's to order.
    run: Option<Run>,
    /// Songs that go before the rest of it.
    ahead: next::Ahead,
    /// Liked songs are still being fetched for that list.
    gather: Option<Gather>,
    /// What Spotify's own shuffle is set to, once it has said. `shuffle` is what the listener chose.
    mixing: Option<bool>,
    /// Requests to play that Spotify hasn't answered yet.
    sending: u32,
    /// Skips on another device that are on their way.
    skips: u32,
    /// Which news from another device is the latest: on what it plays, and on its queue.
    polls: next::Order,
    lists_heard: next::Order,
    turns: Arc<(Mutex<()>, AtomicU64)>,
    /// News about a song that wasn't asked for, and when it came.
    late: Option<(Vec<Heard>, Instant)>,
    /// The list moved on from this place; what follows from that waits until all the news is in.
    due: Option<usize>,
    /// Spotify has only the song that is on: when to offer it the rest again, and how often that failed.
    again: Option<(Instant, u32)>,
    /// Until then, a different shuffle setting at Spotify is a leftover to correct, not news.
    mix_until: Option<Instant>,
    poll_at: Option<Instant>,
    /// Ignore polled state until then, so an answer from before a click can't undo it.
    settle: Instant,

    pub toast: Option<(String, Instant)>,
    pub lists: lists::Lists,
    /// The page the browser would have been sent to.
    #[cfg(test)]
    pub asked_leave: Arc<Mutex<Option<String>>>,
    pub uploads: Vec<(String, u32, Vec<u8>)>,
    pub art: Option<(Vec<u8>, Palette)>,
    art_url: String,
    asked: HashSet<String>,
    pub http: Arc<Http>,
    net: Pool,
    pics: Pool,
    tx: Sender<(u32, Msg)>,
    rx: Receiver<(u32, Msg)>,
    epoch: u32,
    pub tap: Arc<Tap>,
    mute: bool,

    pub book: Book,
    claude: Arc<claude::Client>,
    claude_key: Option<String>,
    pub key_busy: bool,
    pub key_error: Option<String>,
    /// Claude is choosing today's set.
    pub picking: bool,
    pub pick_error: Option<String>,
    matching: bool,
    /// When to look at the calendar again.
    day_check: Instant,
}

impl App {
    pub fn new(cfg: Config, mute: bool) -> Self {
        Self::with_http(cfg, mute, Http::default())
    }
    pub fn with_http(cfg: Config, mute: bool, http: Http) -> Self {
        Self::with(cfg, mute, http, claude::Client::default())
    }
    pub fn with(cfg: Config, mute: bool, http: Http, claude: claude::Client) -> Self {
        let (tx, rx) = channel();
        App {
            volume: cfg.volume, cfg, view: View::Welcome, history: vec![], pop: None, immersive: false, account: Account::Out, sign_in_error: None,
            cancel: Default::default(), liked: Feed::default(), albums: Feed::default(), artists: Feed::default(), playlists: Feed::default(),
            recent: Feed::default(), top_tracks: Feed::default(), top_artists: Feed::default(), details: HashMap::new(), saved: HashMap::new(),
            query: String::new(), found: None, search_error: None, search_due: None, searching: false, now: None, playing: false,
            clock: (0.0, Instant::now()), shuffle: false, repeat: Repeat::Off, queue: vec![], context: String::new(), quality: String::new(),
            device: String::new(), devices: vec![], devices_busy: false, devices_at: None, solo: Solo::Off, solo_gen: 0, engine: Engine::None, parked: None, solo_active: false, want: None, guide_at: None, keyed: false, rekey: false, rekey_busy: false, rekey_error: None, linked_at: None, volume_due: None,
            run: None, ahead: Default::default(), gather: None, mixing: None, again: None, mix_until: None, sending: 0, skips: 0, polls: Default::default(), lists_heard: Default::default(), turns: Arc::default(), due: None, late: None, poll_at: None, settle: Instant::now(), toast: None, lists: Default::default(), #[cfg(test)] asked_leave: Arc::default(), uploads: vec![], art: None, art_url: String::new(), asked: HashSet::new(),
            http: Arc::new(http), net: Pool::new(3, "api"), pics: Pool::new(4, "covers"), tx, rx, epoch: 0, tap: Arc::default(), mute,
            book: Book::load(), claude: Arc::new(claude), claude_key: claude::load_key(), key_busy: false, key_error: None, picking: false, pick_error: None, matching: false, day_check: Instant::now(),
        }
    }

    // ---- plumbing ----
    fn ask<T: Send + 'static>(&self, f: impl FnOnce(&Http) -> Res<T> + Send + 'static, m: impl FnOnce(Res<T>) -> Msg + Send + 'static) {
        let (h, tx, e) = (self.http.clone(), self.tx.clone(), self.epoch);
        self.net.run(move || {
            let _ = tx.send((e, m(f(&h))));
            win::wake();
        });
    }
    pub fn media_sink(&self) -> impl Fn(Button) + Send + 'static {
        let tx = self.tx.clone();
        move |b| {
            let _ = tx.send((u32::MAX, Msg::Media(b)));
            win::wake();
        }
    }
    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
        self.lists.undo = None;
    }
    /// How long a message stays. One that can be undone stays longer.
    pub fn toast_time(&self) -> Duration {
        Duration::from_millis(if self.lists.undo.is_some() { 8000 } else { 4200 })
    }
    fn fail(&mut self, e: ApiError) {
        if e == ApiError::SignedOut {
            self.sign_out();
            self.sign_in_error = Some(e.to_string());
        } else {
            self.say(e.to_string());
        }
    }
    pub fn signed_in(&self) -> bool {
        matches!(self.account, Account::In(_))
    }
    pub fn demo(&self) -> bool {
        self.account == Account::Demo
    }
    fn me(&self) -> String {
        match &self.account { Account::In(p) => p.id.clone(), _ => String::new() }
    }
    /// Whose sound the visualizers should listen to: a process, the whole PC (0) or nothing.
    pub fn listen_to(&self) -> u32 {
        use crate::audio::capture::{OFF, SYSTEM};
        match &self.engine {
            Engine::Soloist { pid, .. } if self.playing => *pid,
            Engine::Connect if self.playing => SYSTEM,
            _ => OFF,
        }
    }
    pub fn position(&self) -> u32 {
        let t = match &self.engine {
            Engine::Demo(s) => s.shared.pos.load(Ordering::Relaxed) as f64 / 48.0,
            _ => self.clock.0 + if self.playing { self.clock.1.elapsed().as_secs_f64() * 1000.0 } else { 0.0 },
        };
        (t.max(0.0) as u32).min(self.now.as_ref().map(|t| t.ms).unwrap_or(0))
    }
    /// When the app next has something to do on its own.
    pub fn due(&self) -> Option<Instant> {
        [self.poll_at, self.ahead_due(), self.devices_at.filter(|_| self.pop == Some(Pop::Devices)), self.search_due, self.volume_due, self.guide_at, self.wants_daily().then_some(self.day_check), self.toast.as_ref().map(|t| t.1 + self.toast_time() + Duration::from_millis(400))].into_iter().flatten().min()
    }

    // ---- account ----
    pub fn start(&mut self, demo: bool) {
        if demo {
            self.enter_demo();
        } else if self.http.signed_in() {
            self.account = Account::In(Profile::default());
            self.enter_library();
        }
    }
    fn reset(&mut self) {
        self.epoch += 1;
        if self.demo() {
            self.book = Book::load();
        }
        self.matching = false;
        self.engine = Engine::None;
        (self.parked, self.solo_active, self.volume_due) = (None, false, None);
        (self.want, self.guide_at, self.keyed, self.linked_at) = (None, None, false, None);
        (self.rekey, self.rekey_busy, self.rekey_error) = (false, false, None);
        self.solo_gen += 1;
        self.solo = Solo::Off;
        self.liked = Feed::default();
        self.albums = Feed::default();
        self.artists = Feed::default();
        self.playlists = Feed::default();
        self.recent = Feed::default();
        self.top_tracks = Feed::default();
        self.top_artists = Feed::default();
        self.details.clear();
        self.lists.stop();
        self.lists = Default::default();
        self.saved.clear();
        self.history.clear();
        self.queue.clear();
        self.ahead = Default::default();
        (self.run, self.gather, self.mixing, self.mix_until, self.sending, self.due, self.again, self.late) = (None, None, None, None, 0, None, None, None);
        self.skips = 0;
        self.turns.1.fetch_add(1, Ordering::Relaxed);
        self.devices.clear();
        (self.found, self.now, self.playing, self.pop, self.poll_at) = (None, None, false, None, None);
        self.query.clear();
        self.quality.clear();
        self.device.clear();
        self.immersive = false;
    }
    fn sign_out(&mut self) {
        self.reset();
        self.http.set_tokens(None);
        self.account = Account::Out;
        self.view = View::Welcome;
    }
    fn sign_in(&mut self, client: String) {
        let client = client.trim().to_string();
        self.sign_in_error = None;
        if !auth::valid_client_id(&client) {
            self.sign_in_error = Some("A Client ID is 32 letters and digits, from your app's page on Spotify's dashboard.".into());
            return;
        }
        self.cfg.client_id = client.clone();
        self.cfg.save();
        match auth::begin(&self.http.accounts, &client) {
            Ok(a) => {
                win::open(&a.url);
                self.cancel = Arc::default();
                let c = self.cancel.clone();
                self.account = Account::Waiting;
                self.ask(move |h| auth::finish(h, a, &c), Msg::Tokens);
            }
            Err(e) => self.sign_in_error = Some(format!("Couldn't open a local port for the sign-in: {e}")),
        }
    }
    fn enter_library(&mut self) {
        self.view = View::Home;
        self.lists.allowed = self.http.edits_lists();
        self.ask(|h| h.me(), Msg::Me);
        self.load(&View::Home);
        self.engine = Engine::Connect;
        self.poll_at = Some(Instant::now());
        self.start_soloist();
        self.day_check = Instant::now();
        self.match_picks();
    }
    pub fn enter_demo(&mut self) {
        self.reset();
        self.account = Account::Demo;
        self.view = View::Home;
        self.liked = Feed::full(demo::liked());
        self.albums = Feed::full(demo::albums());
        self.artists = Feed::full(demo::artists());
        self.playlists = Feed::full(demo::playlists());
        self.recent = Feed::full((0..12).map(|i| demo::track(i * 4 + i % 3)).collect());
        self.top_tracks = Feed::full((0..10).map(|i| demo::track(i * 17 + 6)).collect());
        self.top_artists = Feed::full(demo::artists());
        self.saved = self.liked.items.iter().map(|t| (t.uri.clone(), true)).chain(self.albums.items.iter().chain(&self.playlists.items).chain(&self.artists.items).map(|c| (c.uri.clone(), true))).collect();
        self.device = "This PC".into();
        self.quality = "Generated".into();
        self.engine = Engine::Demo(Synth::start(self.tap.clone(), self.mute));
        self.book = demo::book();
        self.fetch_pins();
        self.volume_to_synth();
        self.begin_run(Run::new(demo::liked(), 0, false), None);
        self.toggle();
    }

    // ---- library ----
    /// Fetches what a page starts with. `load` alone would ask for the page after that too.
    fn enter(&mut self, v: &View) {
        let there = match v { View::Liked => self.liked.loaded, View::Albums => self.albums.loaded, View::Artists => self.artists.loaded, _ => false };
        if !there { self.load(v) }
    }
    /// Starts whatever the view still needs; cheap to call every frame.
    pub fn load(&mut self, v: &View) {
        if !self.signed_in() {
            return;
        }
        let me = self.me();
        match v {
            View::Home => {
                // Only what the page shows is asked for, and only first pages.
                let has = |w: What| self.cfg.home.iter().any(|m| m.what == w);
                let (rec, top, art, liked, albums) = (has(What::Recent), has(What::Repeat), has(What::TopArtists), has(What::Liked), has(What::Albums));
                if rec && self.recent.want().is_some() { self.ask(|h| h.recent(), Msg::Recent) }
                if top && self.top_tracks.want().is_some() { self.ask(|h| h.top_tracks(), Msg::TopTracks) }
                if art && self.top_artists.want().is_some() { self.ask(|h| h.top_artists(), Msg::TopArtists) }
                if liked && !self.liked.loaded { self.load(&View::Liked) }
                if albums && !self.albums.loaded { self.load(&View::Albums) }
                self.fetch_pins();
            }
            View::Liked => if let Some(at) = self.liked.want() { self.ask(move |h| h.liked(&at), Msg::Liked) },
            View::Albums => if let Some(at) = self.albums.want() { self.ask(move |h| h.albums(&at), Msg::Albums) },
            View::Artists => if let Some(at) = self.artists.want() { self.ask(move |h| h.artists(&at), Msg::Artists) },
            View::Detail(k, id) => {
                let (k, id) = (*k, id.clone());
                let d = self.details.entry((k, id.clone())).or_default();
                let card = d.card.clone();
                let first = !d.tracks.loaded;
                match k {
                    Kind::Album => {
                        if let Some(at) = d.tracks.want() {
                            let (i, i2, i3) = (id.clone(), id.clone(), id.clone());
                            if first {
                                // The album call already carries its first tracks.
                                let tx = self.tx.clone();
                                let e = self.epoch;
                                self.ask(move |h| h.album(&i), move |r| match r {
                                    Ok((c, p)) => {
                                        let _ = tx.send((e, Msg::Card(Kind::Album, i2.clone(), Ok(c))));
                                        Msg::Items(Kind::Album, i2, Ok(p))
                                    }
                                    Err(e) => Msg::Items(Kind::Album, i2, Err(e)),
                                });
                            } else if let Some(c) = card {
                                self.ask(move |h| h.album_items(&i, &at, &c), move |r| Msg::Items(Kind::Album, i3, r));
                            }
                        }
                    }
                    Kind::Playlist => {
                        if first && !d.tracks.busy && d.tracks.error.is_none() && card.as_ref().is_none_or(|c| c.cover.is_empty()) {
                            let (i, i2) = (id.clone(), id.clone());
                            let me = me.clone();
                            self.ask(move |h| h.playlist(&i, &me), move |r| Msg::Card(Kind::Playlist, i2, r));
                        }
                        let d = self.details.get_mut(&(k, id.clone())).unwrap();
                        if let Some(at) = d.tracks.want() {
                            let i2 = id.clone();
                            self.ask(move |h| h.playlist_items(&id, &at), move |r| Msg::Items(Kind::Playlist, i2, r));
                        }
                    }
                    Kind::Artist => {
                        // Spotify no longer lists an artist's popular tracks, so the page is their releases.
                        if card.is_none() && !d.albums.loaded && !d.albums.busy && d.albums.error.is_none() {
                            let (i, i2) = (id.clone(), id.clone());
                            self.ask(move |h| h.artist(&i), move |r| Msg::Card(Kind::Artist, i2, r));
                        }
                        let d = self.details.get_mut(&(k, id.clone())).unwrap();
                        if let Some(at) = d.albums.want() {
                            let i2 = id.clone();
                            self.ask(move |h| h.artist_albums(&id, &at), move |r| Msg::ArtistAlbums(i2, r));
                        }
                    }
                }
            }
            View::Welcome | View::Search | View::Settings | View::Picks => {}
        }
        if self.playlists.items.is_empty() && !me.is_empty() && let Some(at) = self.playlists.want() {
            self.ask(move |h| h.playlists(&at, &me), Msg::Playlists);
        }
    }
    /// Everything known about a playlist, album or artist, wherever it was seen.
    pub fn card_of(&self, k: Kind, id: &str) -> Option<&Card> {
        self.details.get(&(k, id.to_string())).and_then(|d| d.card.as_ref()).filter(|c| !c.cover.is_empty())
            .or_else(|| [&self.playlists.items, &self.albums.items, &self.artists.items, &self.top_artists.items].into_iter().flatten().find(|c| c.kind == k && c.id == id))
    }
    pub fn pinned(&self, k: Kind, id: &str) -> bool {
        self.cfg.home.iter().any(|m| matches!(&m.what, What::Pin(a, b) if *a == k && b == id))
    }
    /// Loads what pinned blocks show: a header for each, tracks or releases for tall ones.
    fn fetch_pins(&mut self) {
        for m in self.cfg.home.clone() {
            let What::Pin(k, id) = m.what else { continue };
            let key = (k, id.clone());
            if self.demo() {
                if !self.details.contains_key(&key) && let Some((c, t, a)) = demo::detail(k, &id) {
                    self.details.insert(key, Detail { card: Some(c), tracks: Feed::full(t), albums: Feed::full(a) });
                }
                continue;
            }
            // Whose playlists are whose is only known once the profile is.
            if self.me().is_empty() {
                continue;
            }
            let known = self.card_of(k, &id).cloned();
            if known.is_some() && m.size != Size::Tall {
                continue;
            }
            let d = self.details.entry(key).or_insert_with(|| Detail { card: known, ..Default::default() });
            if !(if k == Kind::Artist { d.albums.loaded } else { d.tracks.loaded }) {
                self.load(&View::Detail(k, id));
            }
        }
    }
    fn more_playlists(&mut self) {
        let me = self.me();
        if self.playlists.next.is_some() && let Some(at) = self.playlists.want() {
            self.ask(move |h| h.playlists(&at, &me), Msg::Playlists);
        }
    }
    fn go(&mut self, v: View) {
        self.pop = None;
        if v == self.view {
            // From the full screen player, the page underneath may already be the right one.
            self.immersive = false;
            return;
        }
        if let View::Detail(k, id) = &v {
            let key = (*k, id.clone());
            if self.demo() {
                if !self.details.contains_key(&key) && let Some((c, t, a)) = demo::detail(*k, id) {
                    self.details.insert(key, Detail { card: Some(c), tracks: Feed::full(t), albums: Feed::full(a) });
                }
            } else if !self.details.contains_key(&key) {
                // Anything already on screen gives the page its header at once.
                let known = [&self.playlists.items, &self.albums.items, &self.artists.items, &self.top_artists.items].into_iter().flatten()
                    .chain(self.found.iter().flat_map(|(_, f)| f.albums.iter().chain(&f.artists).chain(&f.playlists)))
                    .find(|c| c.kind == *k && c.id == *id).cloned();
                self.details.insert(key, Detail { card: known, ..Default::default() });
            }
            if self.signed_in() {
                let uri = self.uri_of(*k, id);
                self.check_saved(uri);
            }
        }
        let old = std::mem::replace(&mut self.view, v.clone());
        if old != View::Welcome {
            self.history.push(old);
            if self.history.len() > 60 {
                self.history.remove(0);
            }
        }
        self.immersive = false;
        self.enter(&v);
    }
    pub fn uri_of(&self, k: Kind, id: &str) -> String {
        if self.demo() {
            if let Some(c) = self.details.get(&(k, id.to_string())).and_then(|d| d.card.as_ref()) { return c.uri.clone() }
            return demo::detail(k, id).map(|d| d.0.uri).unwrap_or_default();
        }
        format!("spotify:{}:{id}", match k { Kind::Album => "album", Kind::Playlist => "playlist", Kind::Artist => "artist" })
    }
    fn check_saved(&mut self, uri: String) {
        if self.signed_in() && uri.starts_with("spotify:") && !self.saved.contains_key(&uri) {
            let u = vec![uri];
            let q = u.clone();
            self.ask(move |h| h.contains(&q), move |r| Msg::Saved(u, r));
        }
    }

    // ---- playback ----
    fn set_track(&mut self, t: Option<Track>) {
        let changed = t.as_ref().map(|t| &t.uri) != self.now.as_ref().map(|t| &t.uri);
        if changed && let Some(t) = &t {
            self.check_saved(t.uri.clone());
            self.left_queue(&t.uri);
        }
        self.now = t;
        let Some(t) = &self.now else { return };
        let url = if t.cover.is_empty() { t.thumb.clone() } else { t.cover.clone() };
        if url != self.art_url && !url.is_empty() {
            self.art_url = url.clone();
            let (h, tx, e) = (self.http.clone(), self.tx.clone(), self.epoch);
            self.pics.run(move || {
                let r = picture(&h, &url, 512).map(|p| { let c = crate::palette::extract(&p); (p, c) });
                let _ = tx.send((e, Msg::Art(url, r)));
                win::wake();
            });
        }
    }
    fn set_clock(&mut self, ms: f64) {
        self.clock = (ms, Instant::now());
    }
    fn demo_start(&mut self, uri: &str) {
        let seed = uri.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        if let Engine::Demo(s) = &self.engine {
            s.shared.seed.store(seed, Ordering::Relaxed);
            s.shared.pos.store(0, Ordering::Relaxed);
            s.shared.playing.store(self.playing, Ordering::Relaxed);
        }
    }
    fn demo_step(&mut self, by: isize) {
        if by > 0 && let Some(t) = self.take_held() {
            self.playing = true;
            self.set_clock(0.0);
            self.demo_start(&t.uri);
            return self.set_track(Some(t));
        }
        // Back from a song in between: to the one before it.
        let by = if by < 0 && self.ahead.on { 0 } else { by };
        if let Some(r) = &self.run {
            let at = (r.at as isize + by).rem_euclid(r.len() as isize);
            self.run_from(at as usize, None);
        }
    }
    fn volume_to_synth(&self) {
        if let Engine::Demo(s) = &self.engine {
            s.shared.volume.store((self.volume as f32 / 100.0).to_bits(), Ordering::Relaxed);
        }
    }
    fn transport(&mut self, m: &'static str, verb: String) {
        self.ask(move |h| h.transport(m, &verb), Msg::Did);
        self.settle = Instant::now() + Duration::from_millis(900);
        self.poll_at = Some(Instant::now() + Duration::from_millis(1000));
    }
    /// Returns whether it could start.
    fn play(&mut self, tracks: Vec<Track>, at: usize, context: Option<String>) -> bool {
        let Some(t) = tracks.get(at).cloned() else { return false };
        self.gather = None;
        if self.unlinked() {
            self.hold(Some(Want::Tracks(tracks, at, context)));
            return false;
        }
        self.queue.clear();
        self.fresh();
        if self.demo() || context.is_none() {
            return self.begin_run(Run::new(tracks, at, self.shuffle), context);
        }
        // An album or playlist keeps Spotify's own order, and its shuffle.
        self.run = None;
        self.set_track(Some(t.clone()));
        self.set_clock(0.0);
        self.playing = true;
        self.context = context.clone().unwrap_or_default();
        self.send(context, vec![], t.uri, None);
        true
    }
    fn begin_run(&mut self, r: Option<Run>, context: Option<String>) -> bool {
        let Some(mut r) = r else {
            self.say("Spotify can't play files that are stored on a PC");
            return false;
        };
        let at = r.at;
        self.carry_over(&mut r);
        self.run = Some(r);
        self.context = context.unwrap_or_default();
        self.run_from(at, None);
        true
    }
    /// Plays the list from its `at`th song and gives Spotify the songs that follow. With `ms` that
    /// song is already on, and carries on from there.
    fn run_from(&mut self, at: usize, ms: Option<u32>) {
        let demo = self.demo();
        let Some(r) = &mut self.run else { return };
        // What Spotify said comes next was counted from another place.
        if at != r.at { self.queue.clear() }
        self.ahead.on = false;
        let uris = r.give(at);
        let Some(t) = r.get(r.at).cloned() else { return };
        if ms.is_none() { self.again = None }
        self.set_track(Some(t.clone()));
        self.playing = true;
        if ms.is_none() { self.set_clock(0.0) }
        if demo { self.demo_start(&t.uri) } else { self.send(None, uris, t.uri, ms) }
    }
    /// Gives Spotify what follows, while the song that is on carries on from `ms`.
    fn resend(&mut self, ms: u32) {
        let Some(r) = &mut self.run else { return };
        if !self.ahead.on {
            let at = r.at;
            return self.run_from(at, Some(ms));
        }
        // That song isn't on the list, but the list goes on after it.
        let Some(t) = &self.now else { return };
        let (uris, uri) = (r.lead_with(&t.uri), t.uri.clone());
        self.playing = true;
        self.send(None, uris, uri, Some(ms));
    }
    fn send(&mut self, context: Option<String>, uris: Vec<String>, first: String, ms: Option<u32>) {
        self.settle = Instant::now() + Duration::from_millis(1500);
        let solo = matches!(self.engine, Engine::Soloist { .. });
        let known = self.devices.iter().find(|d| if solo { d.name == soloist::NAME } else { d.active }).map(|d| d.id.clone());
        let (uri, offset) = (first.clone(), context.is_some().then_some(first));
        // A PC linked seconds ago can take a moment to show up in the account's device list.
        let tries = if self.linked_at.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) { 5 } else { 1 };
        let (mix, carry) = (self.set_mix(), ms.is_some());
        let (turn, asked) = (self.turn(), Instant::now());
        self.ask(move |h| {
            let Some(_turn) = turn.wait() else { return Ok(()) };
            let mut id = known;
            for i in 0..if solo { tries } else { 0 } {
                if id.is_some() { break }
                if i > 0 { std::thread::sleep(Duration::from_millis(600)) }
                id = h.devices()?.into_iter().find(|d| d.name == soloist::NAME).map(|d| d.id);
            }
            if solo && id.is_none() {
                return Err(ApiError::Hidden(String::new()));
            }
            if let Some(on) = mix { h.mix(on, id.as_deref()) }
            // The song went on while this was waiting.
            let ms = ms.map_or(0, |ms| ms + asked.elapsed().as_millis() as u32);
            h.play(id.as_deref(), context.as_deref(), &uris, offset.as_deref(), ms)
        }, move |r| if carry { Msg::Carried(r) } else { Msg::Played(r, Some(uri)) });
        self.poll_at = Some(Instant::now() + Duration::from_millis(1500));
    }
    /// Requests to play run on several threads. This keeps them in order, and drops all but the newest.
    fn turn(&mut self) -> Turn {
        self.sending += 1;
        Turn(self.turns.clone(), self.turns.1.fetch_add(1, Ordering::Relaxed) + 1)
    }
    /// Whether Spotify should shuffle. Never a list Dashify has already put in order.
    fn mix_wanted(&self) -> bool {
        self.shuffle && self.run.is_none()
    }
    /// Gets Spotify's shuffle right for what is about to play. Returns what is left to ask of the Web API.
    fn set_mix(&mut self) -> Option<bool> {
        self.mix_until = Some(Instant::now() + Duration::from_secs(6));
        let on = self.mix_wanted();
        match &self.engine {
            Engine::Soloist { s, .. } if self.solo_active => {
                if self.mixing != Some(on) { s.shuffle(on) }
                None
            }
            // What was heard last came from a player that isn't the one about to play.
            Engine::Soloist { .. } => Some(on),
            _ => Some(on).filter(|_| self.mixing != Some(on)),
        }
    }
    /// Asks once more when Spotify's shuffle still isn't what this music needs.
    fn fix_mix(&mut self) {
        let on = self.mix_wanted();
        if self.mixing == Some(on) || self.mix_until.take().is_none_or(|t| t < Instant::now()) { return }
        match &self.engine {
            Engine::Soloist { s, .. } => s.shuffle(on),
            Engine::Connect => self.transport("PUT", format!("shuffle?state={on}")),
            _ => {}
        }
    }
    fn play_card(&mut self, c: Card) {
        if self.demo() {
            let kept = self.details.get(&(c.kind, c.id.clone())).map(|d| d.tracks.items.clone());
            if let Some(t) = kept.or_else(|| demo::detail(c.kind, &c.id).map(|d| d.1)) {
                let at = if self.shuffle { crate::run::random() as usize % t.len().max(1) } else { 0 };
                self.play(t, at, Some(c.uri));
            }
            return;
        }
        self.gather = None;
        if self.unlinked() {
            return self.hold(Some(Want::Card(c)));
        }
        self.run = None;
        self.queue.clear();
        self.fresh();
        self.context = c.uri.clone();
        self.settle = Instant::now() + Duration::from_millis(1500);
        let mix = self.set_mix();
        if let Engine::Soloist { s, .. } = &self.engine {
            if let Some(on) = mix { s.shuffle(on) }
            s.play_uri(&c.uri);
            // A list that was about to start stays out of the way.
            self.turns.1.fetch_add(1, Ordering::Relaxed);
        } else {
            let known = self.devices.iter().find(|d| d.active).map(|d| d.id.clone());
            let turn = self.turn();
            self.ask(move |h| {
                let Some(_turn) = turn.wait() else { return Ok(()) };
                if let Some(on) = mix { h.mix(on, known.as_deref()) }
                h.play(known.as_deref(), Some(&c.uri), &[], None, 0)
            }, |r| Msg::Played(r, None));
            self.poll_at = Some(Instant::now() + Duration::from_millis(1500));
        }
    }

    // ---- Liked Songs ----
    fn genre_of(&self, t: &Track) -> u32 {
        crate::genre::song(t, if self.demo() { demo::genres } else { crate::genre::of })
    }
    fn liked_in(&self, genre: Option<usize>) -> Vec<Track> {
        self.liked.items.iter().filter(|t| genre.is_none_or(|g| self.genre_of(t) >> g & 1 == 1)).cloned().collect()
    }
    /// Plays all of Liked Songs, or one genre of it, from the song `first` or wherever shuffle
    /// lands. Music starts at once; songs that aren't loaded yet join as they arrive.
    fn play_liked(&mut self, genre: Option<usize>, first: Option<String>) {
        if self.unlinked() {
            return self.hold(Some(Want::Liked(genre, first)));
        }
        let songs = self.liked_in(genre);
        let whole = self.liked.next.is_none();
        if first.is_none() && self.shuffle && genre.is_none() && !whole {
            // The first songs come from anywhere in the library, not just from the newest ones.
            self.fresh();
            self.gather = Some(Gather { genre, lucky: true });
            let total = self.liked.total;
            self.ask(move |h| h.lucky(total, 2), Msg::Lucky);
        } else {
            let at = match first {
                Some(u) => songs.iter().position(|t| t.uri == u).unwrap_or(0),
                None if self.shuffle => crate::run::random() as usize % songs.len().max(1),
                None => 0,
            };
            if self.play(songs, at, None) && !whole { self.gather = Some(Gather { genre, lucky: false }) }
        }
        self.gather_more();
    }
    /// Fetches the next page for the list that is playing, or finishes the list.
    fn gather_more(&mut self) {
        let Some(g) = &self.gather else { return };
        if g.lucky { return }
        let genre = g.genre;
        if self.liked.next.is_some() && self.liked.error.is_none() {
            return self.load(&View::Liked);
        }
        if self.liked.busy { return }
        self.gather = None;
        if self.liked.error.is_some() {
            self.say(format!("Couldn't get all your liked songs, so this plays {} of {}", self.liked.items.len(), self.liked.total));
        }
        let (all, keep) = (self.liked_in(genre), self.playing);
        if let Some(r) = &mut self.run { r.grow(all, keep) }
        self.follow_up();
    }
    /// After the order changed: if Spotify is on the last song it has, it needs the next ones now.
    fn follow_up(&mut self) {
        let ms = self.position();
        // The player may still be starting the one song it was told to play by itself.
        if self.again.is_some_and(|a| a.0 > Instant::now()) { return }
        // With a song kept in between, that can wait until that one starts.
        let free = |r: &Run| self.ahead.on || (!r.away && !self.has_held());
        if let Some(r) = &self.run && self.playing && self.sending == 0 && !self.demo() && free(r) && r.at_end_of_piece() && r.left() > 0 {
            self.resend(ms);
        }
    }
    /// The list that is playing is still being fetched.
    pub fn gathering(&self) -> bool {
        self.gather.is_some()
    }
    /// After the list moved on: hands Spotify the next piece at the start of the last song it has,
    /// or the new order after a change.
    fn renew(&mut self, from: usize) {
        if self.demo() { return }
        let (ms, repeat) = (self.position(), self.repeat == Repeat::Context);
        let Some(r) = &mut self.run else { return };
        let more = r.at_end_of_piece() && r.left() > 0;
        if !self.playing {
            r.stale |= more;
        } else if repeat && !self.ahead.on && r.wrapped(from) {
            self.run_from(0, None);
        } else if r.left() > 0 && (r.stale || more) {
            self.resend(ms);
        }
    }
    /// Soloist is the player, but it can't play yet: it is starting, or has no Spotify account.
    fn unlinked(&self) -> bool {
        matches!(self.engine, Engine::Soloist { .. }) && self.solo != Solo::Ready
    }
    /// Keeps what was asked for until this PC can play, and says what is missing.
    fn hold(&mut self, w: Option<Want>) {
        if let Some(w) = w {
            self.want = Some((w, Instant::now()));
        }
        self.playing = false;
        if self.solo == Solo::Pair && self.guide_at.is_none() { self.guide() } else { self.say("Starting the player on this PC…") }
    }
    fn guide(&mut self) {
        self.guide_at = None;
        self.open(Pop::Devices);
    }
    fn take_want(&mut self) -> Option<Want> {
        self.want.take().filter(|w| w.1.elapsed() < WANT_FOR).map(|w| w.0)
    }
    fn begin(&mut self, w: Want) {
        match w {
            Want::Tracks(t, at, context) => { self.play(t, at, context); }
            Want::Liked(genre, first) => self.play_liked(genre, first),
            Want::Card(c) => self.play_card(c),
        }
    }
    /// The name of what starts once this PC is linked.
    pub fn waiting(&self) -> Option<&str> {
        self.want.as_ref().filter(|w| w.1.elapsed() < WANT_FOR).map(|(w, _)| match w {
            Want::Tracks(t, at, _) => t[*at].name.as_str(),
            Want::Liked(_, Some(u)) => self.liked.items.iter().find(|t| t.uri == *u).map_or("Liked Songs", |t| t.name.as_str()),
            Want::Liked(..) => "Liked Songs",
            Want::Card(c) => c.name.as_str(),
        })
    }
    fn linked(&mut self, ready: bool) {
        let was = std::mem::replace(&mut self.solo, if ready { Solo::Ready } else { Solo::Pair });
        if !ready {
            if was != Solo::Pair { self.guide_at = Some(Instant::now() + Duration::from_secs(3)) }
            return;
        }
        if was == Solo::Ready { return }
        // Only a link made just now is news; a saved login coming back is not.
        if was == Solo::Pair && self.guide_at.is_none() {
            self.linked_at = Some(Instant::now());
            self.say("This PC is ready to play");
            if self.pop == Some(Pop::Devices) { self.pop = None }
        }
        (self.guide_at, self.keyed) = (None, false);
        if self.parked.is_none() && let Some(w) = self.take_want() { self.begin(w) }
    }
    fn toggle(&mut self) {
        if self.now.is_none() && !self.signed_in() {
            return;
        }
        if self.unlinked() {
            let w = self.now.clone().map(|t| Want::Tracks(vec![t], 0, None));
            return self.hold(w);
        }
        let ms = self.position() as f64;
        self.set_clock(ms);
        self.playing = !self.playing;
        let on = self.playing;
        // The order changed while the music was paused, so Spotify needs the new one before it goes on.
        if on && !self.demo() && let Some(r) = &self.run && r.stale && (!r.away || self.ahead.on) {
            return self.resend(ms as u32);
        }
        match &self.engine {
            Engine::Demo(s) => s.shared.playing.store(on, Ordering::Relaxed),
            Engine::Soloist { s, .. } => if on { s.play() } else { s.pause() },
            Engine::Connect => self.transport("PUT", if on { "play" } else { "pause" }.into()),
            Engine::None => {}
        }
    }
    fn skip(&mut self, by: isize) {
        if self.unlinked() {
            return self.hold(None);
        }
        if by > 0 && !self.demo() && self.skip_to_held() { return }
        // Where Spotify's piece of the list ends, or no longer holds, the next song comes from here.
        if !self.demo() && !(by > 0 && self.lined_up()) && let Some(r) = &self.run && (!r.away || self.ahead.on) {
            let to = match by {
                1 if r.stale || r.at_end_of_piece() => if r.left() > 0 { Some(r.at + 1) } else { Some(0).filter(|_| self.repeat == Repeat::Context) },
                -1 if self.ahead.on => Some(r.at).filter(|_| self.position() <= 3500),
                -1 if r.at > 0 && (r.stale || r.at_start_of_piece()) && self.position() <= 3500 => Some(r.at - 1),
                _ => None,
            };
            if let Some(at) = to { return self.run_from(at, None) }
        }
        match &self.engine {
            Engine::Demo(_) if by < 0 && self.position() > 3500 => self.seek(0),
            Engine::Demo(_) => self.demo_step(by),
            Engine::Soloist { s, .. } => if by > 0 { s.next() } else { s.prev() },
            Engine::Connect => self.transport("POST", if by > 0 { "next" } else { "previous" }.into()),
            Engine::None => {}
        }
    }
    fn seek(&mut self, ms: u32) {
        self.set_clock(ms as f64);
        match &self.engine {
            Engine::Demo(s) => s.shared.pos.store(ms as u64 * 48, Ordering::Relaxed),
            Engine::Soloist { s, .. } => s.seek(ms as u64),
            Engine::Connect => self.transport("PUT", format!("seek?position_ms={ms}")),
            Engine::None => {}
        }
    }
    /// Spotify plays the song that is on but didn't take what follows. Tries again a few times.
    fn left_alone(&mut self) {
        let Some(r) = &mut self.run else { return };
        r.alone();
        let n = self.again.map_or(0, |a| a.1) + 1;
        self.again = (n <= 6).then(|| (Instant::now() + Duration::from_millis(1500 << n), n));
    }
    fn answered(&mut self) {
        self.sending = self.sending.saturating_sub(1);
        self.settle = self.settle.max(Instant::now() + Duration::from_millis(800));
    }
    fn hear_all(&mut self, all: Vec<Heard>) {
        let here = self.parked.is_none();
        for h in all {
            match (h, &mut self.late) {
                // Right after a song was asked for, news of another one is usually old. It counts if nothing newer comes.
                (Heard::Track(t), _) if (self.sending > 0 || Instant::now() < self.settle) && self.now.as_ref().is_none_or(|n| n.uri != t.uri) && self.run.as_ref().is_some_and(|r| !r.near(&t)) => self.late = Some((vec![Heard::Track(t)], Instant::now())),
                (Heard::Track(t), _) => { self.late = None; self.hear(Heard::Track(t)) }
                (h @ (Heard::Playing(_) | Heard::At { .. }), Some(l)) => l.0.push(h),
                (h, _) => self.hear(h),
            }
        }
        // Music that just moved to another device is left alone.
        if let Some(i) = self.due.take() && here == self.parked.is_none() { self.renew(i) }
    }
    fn ask_queue(&mut self) {
        match &self.engine {
            Engine::Soloist { s, .. } => s.queue(),
            Engine::Connect => {
                let n = self.lists_heard.ask();
                self.ask(|h| h.queue(), move |r| Msg::Queue(n, r))
            }
            _ => {}
        }
    }
    fn hear(&mut self, h: Heard) {
        match h {
            Heard::Track(t) => {
                let new = self.now.as_ref().is_none_or(|n| n.uri != t.uri);
                if new {
                    if self.already_heard(&t) { return }
                    self.set_clock(0.0);
                    self.ahead.on = self.held_started(&t);
                    // The list stays where it was, but Spotify may need the rest of it now.
                    if self.ahead.on { self.due = self.run.as_ref().map(|r| r.at) }
                }
                let step = self.run.as_mut().filter(|_| !self.ahead.on).map(|r| r.heard(&t));
                self.set_track(Some(t));
                match step {
                    Some(Step::From(i)) => self.due = Some(i),
                    Some(Step::Away) => self.ask_queue(),
                    // Other devices don't send their queue by themselves.
                    _ if new && self.has_moved() && matches!(self.engine, Engine::Connect) => self.ask_queue(),
                    _ => {}
                }
            }
            Heard::Playing(p) => {
                if p != self.playing {
                    let ms = self.position() as f64;
                    self.set_clock(ms);
                    self.playing = p;
                }
            }
            Heard::At { ms, age } => self.set_clock((ms + age) as f64),
            Heard::Volume(v) => self.volume = v,
            Heard::Shuffle(s) => {
                self.mixing = Some(s);
                if self.mix_until.is_some_and(|t| t > Instant::now()) { self.fix_mix() } else if self.run.is_none() { self.shuffle = s }
            }
            Heard::Repeat(r) => self.repeat = r,
            Heard::Queue(q, queued) => {
                self.compare(&q, queued);
                let solo = if let Engine::Soloist { s, .. } = &self.engine { Some(s) } else { None };
                // Soloist announces only the first few. Behind those, the longer list it gave before still holds.
                let few = solo.is_some() && q.len() == soloist::ANNOUNCED;
                let known = if few { self.queue.windows(q.len()).position(|w| w.iter().zip(&q).all(|(a, b)| a.uri == b.uri)) } else { None };
                match known {
                    Some(k) => { self.queue.drain(..k); }
                    None => self.queue = q,
                }
                if few && known != Some(0) && self.pop == Some(Pop::Queue) && let Some(s) = solo { s.queue() }
                // Something else plays, and nothing of the list comes after it: somebody chose other music.
                if self.sending == 0 && Instant::now() >= self.settle && !self.ahead.on && self.run.as_ref().is_some_and(|r| r.away && !r.fits(&self.queue)) {
                    (self.run, self.gather, self.shuffle) = (None, None, self.mixing.unwrap_or(false));
                    self.fresh();
                    self.ahead.queued = queued;
                }
            }
            Heard::Quality(q) => self.quality = q,
            Heard::Context(c) => self.context = c,
            Heard::Device { name, active, ready } => {
                self.device = name;
                if matches!(self.engine, Engine::Soloist { .. }) {
                    // Somebody moved the music elsewhere: keep Soloist ready and follow the other device.
                    if std::mem::replace(&mut self.solo_active, active) && !active {
                        self.park();
                        return;
                    }
                    self.linked(ready);
                }
            }
            Heard::Refused(why) if why.contains("requires authentication") => {
                self.playing = false;
                // Ready until now means the login was lost. Before that, `linked` already deals with it.
                if self.solo == Solo::Ready {
                    self.solo = Solo::Pair;
                    self.guide();
                }
            }
            Heard::Refused(why) => self.say(format!("The player on this PC says: {why}")),
        }
    }
    fn park(&mut self) {
        if matches!(self.engine, Engine::Soloist { .. }) {
            self.parked = Some(std::mem::replace(&mut self.engine, Engine::Connect));
            self.solo_active = false;
            self.poll_at = Some(Instant::now() + Duration::from_millis(1200));
        }
    }
    fn unpark(&mut self) {
        if let Some(e) = self.parked.take() {
            (self.engine, self.poll_at) = (e, None);
        }
    }
    pub fn start_soloist(&mut self) {
        self.start_soloist_with(None);
    }
    /// Starts the player again, giving it a new API key first if there is one.
    fn start_soloist_with(&mut self, key: Option<String>) {
        self.parked = None;
        self.rekey_busy = false;
        if !self.cfg.use_soloist || !self.signed_in() {
            self.solo = Solo::Off;
            return;
        }
        let Some(exe) = soloist::locate(&self.cfg.soloist) else {
            self.solo = Solo::Missing;
            return;
        };
        let volume = self.volume;
        if matches!(self.engine, Engine::Soloist { .. }) { self.playing = false }
        self.rekey_busy = key.is_some();
        self.run_soloist(|on| Soloist::start(exe, volume, key, on));
    }
    /// Looks at the other device now, not in a few seconds.
    #[cfg(test)]
    pub fn hurry(&mut self) {
        self.settle = Instant::now();
        self.mix_until = None;
        if self.poll_at.is_some() { self.poll_at = Some(Instant::now()) }
        if let Some(a) = &mut self.again { a.0 = a.0.min(Instant::now() + Duration::from_millis(100)) }
    }
    #[cfg(test)]
    pub fn all_sent(&self) -> bool {
        self.sending == 0 && self.skips == 0 && self.again.is_none()
    }
    #[cfg(test)]
    pub fn attach_soloist(&mut self, port: u16) {
        self.run_soloist(|on| Soloist::attach(port, on));
    }
    fn run_soloist(&mut self, f: impl FnOnce(Box<dyn Fn(Status) + Send>) -> Soloist) {
        self.solo_gen += 1;
        self.solo = Solo::Starting;
        self.guide_at = None;
        let (g, tx, e) = (self.solo_gen, self.tx.clone(), self.epoch);
        let s = f(Box::new(move |st| {
            let _ = tx.send((e, Msg::Soloist(g, st)));
            win::wake();
        }));
        self.engine = Engine::Soloist { s, pid: crate::audio::capture::OFF };
        self.poll_at = None;
    }

    // ---- images ----
    pub fn want_image(&mut self, key: &str) {
        if self.asked.contains(key) || self.asked.len() > 4000 {
            return;
        }
        let Some((size, url)) = key.split_once('|') else { return };
        let (size, url, key) = (size.parse::<u32>().unwrap_or(96), url.to_string(), key.to_string());
        self.asked.insert(key.clone());
        let (h, tx, e) = (self.http.clone(), self.tx.clone(), self.epoch);
        self.pics.run(move || {
            let _ = tx.send((e, Msg::Image(key, picture(&h, &url, size))));
            win::wake();
        });
    }
    /// The renderer dropped it; the next sighting may ask again.
    pub fn forget_image(&mut self, key: &str) {
        self.asked.remove(key);
    }
    pub fn forget_images(&mut self) {
        self.asked.clear();
        self.art_url.clear();
        let t = self.now.clone();
        self.set_track(t);
    }

    // ---- events ----
    /// Handles finished work and timers. True when something visible may have changed.
    pub fn update(&mut self, visible: bool) -> bool {
        let mut any = false;
        while let Ok((e, m)) = self.rx.try_recv() {
            if e == self.epoch || e == u32::MAX {
                self.on(m);
                any = true;
            }
        }
        let now = Instant::now();
        if self.search_due.is_some_and(|t| t <= now) {
            self.search_due = None;
            let (q, me) = (self.query.trim().to_string(), self.me());
            if self.demo() {
                self.found = Some((q.clone(), demo::search(&q)));
                self.searching = false;
            } else if self.signed_in() {
                let q2 = q.clone();
                self.ask(move |h| h.search(&q, &me), move |r| Msg::Found(q2, r));
            }
            any = true;
        }
        if self.toast.as_ref().is_some_and(|t| t.1.elapsed() > self.toast_time() + Duration::from_millis(300)) {
            self.toast = None;
            any = true;
        }
        if self.volume_due.is_some_and(|t| t <= now) {
            self.volume_due = None;
            if matches!(self.engine, Engine::Connect) {
                self.transport("PUT", format!("volume?volume_percent={}", self.volume));
            }
        }
        if self.guide_at.is_some_and(|t| t <= now) {
            self.guide_at = None;
            if std::mem::take(&mut self.keyed) || self.want.is_some() { self.guide() } else { self.say("This PC isn't linked to Spotify yet") }
            any = true;
        }
        if self.devices_at.is_some_and(|t| t <= now) && self.pop == Some(Pop::Devices) && self.signed_in() {
            self.devices_at = (!visible).then(|| now + Duration::from_secs(30));
            if visible { self.ask(|h| h.devices(), Msg::Devices) }
        }
        if self.poll_at.is_some_and(|t| t <= now) && matches!(self.engine, Engine::Connect) {
            self.poll_at = Some(now + Duration::from_secs(if !visible { 30 } else if self.playing { 5 } else { 12 }));
            let n = self.polls.ask();
            self.ask(|h| h.playback(), move |r| Msg::Playback(n, r));
        }
        if self.sending == 0 && self.settle <= now && let Some((l, t)) = self.late.take() {
            let since = t.elapsed().as_millis() as u64;
            self.hear_all(l.into_iter().map(|h| if let Heard::At { ms, age } = h { Heard::At { ms, age: age + if self.playing { since } else { 0 } } } else { h }).collect());
            any = true;
        }
        if let Some((at, n)) = self.again && at <= now && self.sending == 0 {
            // Counts on if this fails too. Resuming or the next song also tries.
            self.again = Some((now, n));
            self.follow_up();
            if self.sending == 0 { self.again = None }
        }
        self.ahead_update(now);
        if self.wants_daily() && self.day_check <= now {
            self.day_check = now + Duration::from_secs(600);
            // A window nobody looks at shouldn't spend their money.
            if visible && self.book.today().is_none() && (self.book.tries.0 != claude::today() || self.book.tries.1 < 2) {
                self.pick();
                any = true;
            }
        }
        if self.demo() && self.playing && let Some(t) = &self.now && self.position() + 40 >= t.ms {
            if self.repeat == Repeat::Track { self.seek(0) } else { self.demo_step(1) }
            any = true;
        }
        any
    }
    fn on(&mut self, m: Msg) {
        // Errors on pages are shown in place; only a lost session changes the whole app.
        let gone = |e: Option<ApiError>| e.filter(|e| *e == ApiError::SignedOut);
        let one = |r: Res<Vec<Track>>| r.map(|v| Page { total: v.len() as u32, items: v, next: None });
        let cards = |r: Res<Vec<Card>>| r.map(|v| Page { total: v.len() as u32, items: v, next: None });
        let lost = match m {
            Msg::Tokens(Ok(_)) if self.account != Account::Waiting => None,
            Msg::Tokens(Ok(t)) => {
                self.http.set_tokens(Some(t));
                self.account = Account::In(Profile::default());
                self.enter_library();
                None
            }
            Msg::Tokens(Err(e)) => {
                if self.account == Account::Waiting {
                    self.account = Account::Out;
                    self.sign_in_error = Some(e.to_string());
                }
                None
            }
            Msg::Me(Ok(p)) => {
                self.account = Account::In(p);
                let v = self.view.clone();
                self.enter(&v);
                None
            }
            Msg::Me(Err(e)) => { if e != ApiError::SignedOut { self.say(e.to_string()) }; Some(e).filter(|e| *e == ApiError::SignedOut) }
            Msg::Liked(r) => {
                if let Ok(p) = &r {
                    self.saved.extend(p.items.iter().map(|t| (t.uri.clone(), true)));
                }
                let e = self.liked.land(r);
                self.gather_more();
                gone(e)
            }
            Msg::Albums(r) => gone(self.albums.land(r)),
            Msg::Artists(r) => gone(self.artists.land(r)),
            Msg::Playlists(r) => {
                let e = self.playlists.land(r);
                // The sidebar asks for the rest of a very long list when it is scrolled or searched.
                if self.playlists.items.len() < 400 { self.more_playlists() }
                gone(e)
            }
            Msg::Recent(r) => gone(self.recent.land(one(r))),
            Msg::TopTracks(r) => gone(self.top_tracks.land(one(r))),
            Msg::TopArtists(r) => gone(self.top_artists.land(cards(r))),
            Msg::Card(k, id, r) => match r {
                Ok(c) => { self.details.entry((k, id)).or_default().card = Some(c); None }
                Err(e) => gone(Some(e)),
            },
            Msg::Items(k, id, r) => gone(self.details.entry((k, id)).or_default().tracks.land(r)),
            Msg::ArtistAlbums(id, r) => gone(self.details.entry((Kind::Artist, id)).or_default().albums.land(r)),
            Msg::Found(q, r) => {
                if q == self.query.trim() {
                    self.searching = false;
                    match r {
                        Ok(f) => { self.found = Some((q, f)); self.search_error = None; None }
                        Err(e) => { self.search_error = Some(e.to_string()); gone(Some(e)) }
                    }
                } else { None }
            }
            Msg::Saved(u, Ok(v)) => { self.saved.extend(u.into_iter().zip(v)); None }
            Msg::Held(id, r) => { self.looked(id, r); None }
            Msg::Put { list, track, on, at, r } => { self.put_done(list, *track, on, at, r); None }
            Msg::Made(t, r) => { self.list_made(*t, r); None }
            Msg::Granted(r) => { self.granted(r); None }
            Msg::Kept(uri, was, Err(e)) => { self.saved.insert(uri, was); self.fail(e); None }
            Msg::Devices(r) => {
                self.devices_busy = false;
                self.devices_at = r.is_ok().then(|| Instant::now() + Duration::from_secs(5));
                match r { Ok(d) => { self.devices = d; None } Err(e) => { self.fail(e); None } }
            }
            Msg::Playback(n, _) if self.skips > 0 || !self.polls.is_news(n) => None,
            Msg::Queue(n, _) if self.skips > 0 || !self.lists_heard.is_news(n) => None,
            Msg::Skipped(r) => { self.skipped(); return self.on(Msg::Did(r)) }
            Msg::Playback(_, r) => match r {
                Ok(h) if Instant::now() >= self.settle && matches!(self.engine, Engine::Connect) => {
                    if h.is_empty() { self.playing = false }
                    self.hear_all(h);
                    // Look again right after this track should end.
                    if self.playing && let Some(t) = &self.now {
                        let left = Duration::from_millis(t.ms.saturating_sub(self.position()) as u64 + 700);
                        self.poll_at = self.poll_at.map(|p| p.min(Instant::now() + left));
                    }
                    None
                }
                Ok(_) => { self.poll_at = Some(self.settle + Duration::from_millis(100)); None }
                Err(ApiError::Quota(s)) => { self.poll_at = Some(Instant::now() + Duration::from_secs(s.clamp(60, 3600))); self.say(ApiError::Quota(s).to_string()); None }
                Err(e) => gone(Some(e)),
            },
            // The Web API doesn't say which of these somebody added.
            Msg::Queue(_, Ok(q)) => { self.hear(Heard::Queue(q, 0)); None }
            Msg::Passed(u, Err(e)) => { self.not_passed(&u); return self.on(Msg::Did(Err(e))) }
            Msg::Passed(_, Ok(())) => { if self.pop == Some(Pop::Queue) { self.ask_queue() } None }
            Msg::Lucky(r) => {
                // Something else may have been asked for in the meantime.
                if self.gather.as_ref().is_some_and(|g| g.lucky) {
                    let mut songs = r.unwrap_or_default();
                    let lead = songs.len();
                    songs.extend(self.liked.items.iter().filter(|t| !songs[..lead].iter().any(|s| s.uri == t.uri)).cloned().collect::<Vec<_>>());
                    self.queue.clear();
                    self.begin_run(Run::led(songs, lead.max(1)), None);
                    self.gather = Some(Gather { genre: None, lucky: false });
                    self.gather_more();
                }
                None
            }
            Msg::Carried(Err(e)) if !matches!(e, ApiError::SignedOut) => {
                self.answered();
                self.left_alone();
                None
            }
            Msg::Played(Ok(()), _) | Msg::Carried(Ok(())) => {
                self.answered();
                self.again = None;
                // The list may have grown while Spotify was answering.
                self.follow_up();
                match self.engine {
                    Engine::Soloist { .. } => self.fix_mix(),
                    _ if self.pop == Some(Pop::Queue) => self.ask_queue(),
                    _ => {}
                }
                None
            }
            Msg::Carried(Err(e)) => { self.answered(); gone(Some(e)) }
            Msg::Played(Err(e), uri) => {
                self.answered();
                // Something newer is on its way, and decides.
                if self.sending > 0 { return }
                match (&self.engine, uri) {
                    // Soloist can still start the track itself when the Web API can't reach it.
                    (Engine::Soloist { s, .. }, Some(u)) if !matches!(e, ApiError::SignedOut) => {
                        s.play_uri(&u);
                        self.left_alone();
                    }
                    _ => {
                        self.playing = false;
                        if matches!(e, ApiError::Hidden(_)) {
                            self.say("Pick a device to play on");
                            self.open(Pop::Devices);
                        } else {
                            self.fail(e);
                        }
                    }
                }
                None
            }
            Msg::Did(Err(e)) => {
                if matches!(&e, ApiError::Hidden(_)) {
                    self.playing = false;
                    self.say("Nothing is playing yet. Pick a device first");
                    self.open(Pop::Devices);
                } else {
                    self.fail(e);
                }
                None
            }
            Msg::Image(key, Some(px)) => {
                let size = key.split('|').next().and_then(|s| s.parse().ok()).unwrap_or(96);
                self.uploads.push((key, size, px));
                None
            }
            Msg::Art(url, Some(a)) => { if url == self.art_url { self.art = Some(a) }; None }
            Msg::Soloist(g, st) if g == self.solo_gen => {
                match st {
                    Status::Running(p) => for e in [Some(&mut self.engine), self.parked.as_mut()].into_iter().flatten() {
                        if let Engine::Soloist { pid, .. } = e { *pid = p }
                    },
                    Status::Heard(h) => {
                        if h.iter().any(|x| matches!(x, Heard::Device { active: true, .. })) {
                            self.unpark();
                        }
                        if self.parked.is_none() {
                            self.hear_all(h);
                        } else if let Some(r) = h.iter().find_map(|x| if let Heard::Device { ready, .. } = x { Some(*ready) } else { None }) {
                            self.linked(r);
                        }
                    }
                    Status::Key(r) => {
                        self.rekey_busy = false;
                        match r {
                            Ok(()) => { (self.rekey, self.rekey_error, self.keyed) = (false, None, true); self.say("API key saved") }
                            Err(e) => (self.rekey, self.rekey_error) = (true, Some(e)),
                        }
                    }
                    Status::Stopped(why) => {
                        crate::log!("soloist stopped: {why}");
                        self.guide_at = None;
                        if self.want.take().is_some() | std::mem::take(&mut self.keyed) { self.say(why.clone()) }
                        self.solo = Solo::Failed(why);
                        if self.parked.take().is_none() { self.playing = false }
                        self.engine = Engine::Connect;
                        self.poll_at = Some(Instant::now() + Duration::from_secs(1));
                    }
                }
                None
            }
            Msg::ClaudeKey(k, r) => {
                self.key_busy = false;
                match r {
                    Ok(()) => {
                        claude::save_key(Some(&k));
                        (self.claude_key, self.key_error, self.pick_error) = (Some(k), None, None);
                        self.book.tries.1 = 0;
                        self.day_check = Instant::now();
                        self.say(if self.demo() || self.book.taste.ready() { "Claude is connected" } else { "Claude is connected. Now tell it what you love" });
                    }
                    Err(e) => self.key_error = Some(e.to_string()),
                }
                None
            }
            Msg::Picked(r) => {
                self.picking = false;
                match r {
                    Ok(d) => {
                        // The set belongs to the real library even if demo mode was opened meanwhile.
                        if self.demo() {
                            let mut b = Book::load();
                            b.add(d);
                            b.save();
                        } else {
                            self.book.add(d);
                            self.book.save();
                            self.match_picks();
                        }
                    }
                    Err(e) => self.pick_error = Some(e.to_string()),
                }
                None
            }
            Msg::Matched(title, artist, r) => {
                let left = |b: &Book| b.days.first().is_some_and(|d| d.picks.iter().any(|p| !p.looked));
                match r {
                    Ok(t) => {
                        if let Some(p) = self.book.days.first_mut().and_then(|d| d.picks.iter_mut().find(|p| p.title == title && p.artist == artist)) {
                            (p.track, p.looked) = (t, true);
                        }
                        if !left(&self.book) {
                            self.matching = false;
                            self.book.save();
                        }
                        None
                    }
                    Err(e) => {
                        self.matching = false;
                        if e != ApiError::SignedOut { self.say(e.to_string()) }
                        gone(Some(e))
                    }
                }
            }
            Msg::Media(b) => {
                match b {
                    Button::Play if !self.playing => self.toggle(),
                    Button::Pause if self.playing => self.toggle(),
                    Button::Next => self.skip(1),
                    Button::Prev => self.skip(-1),
                    _ => {}
                }
                None
            }
            Msg::Saved(..) | Msg::Kept(..) | Msg::Queue(..) | Msg::Did(_) | Msg::Image(..) | Msg::Art(..) | Msg::Soloist(..) => None,
        };
        if let Some(e) = lost {
            self.fail(e);
        }
    }
    // ---- Claude ----
    pub fn has_key(&self) -> bool {
        self.claude_key.is_some()
    }
    fn wants_daily(&self) -> bool {
        self.cfg.daily && self.signed_in() && self.claude_key.is_some() && !self.picking && self.book.taste.ready()
    }
    /// Starts a new set. It arrives as `Msg::Picked` minutes later, whatever else happens meanwhile.
    fn pick(&mut self) {
        let Some(key) = self.claude_key.clone().filter(|_| !self.picking) else { return };
        let date = claude::today();
        let n = if self.book.tries.0 == date { self.book.tries.1 + 1 } else { 1 };
        self.book.tries = (date.clone(), n);
        self.book.save();
        (self.picking, self.pick_error) = (true, None);
        let (c, book, tx, model) = (self.claude.clone(), self.book.clone(), self.tx.clone(), &claude::MODELS[self.cfg.model]);
        std::thread::spawn(move || {
            let _ = tx.send((u32::MAX, Msg::Picked(c.choose(&key, model, &book, &date))));
            win::wake();
        });
    }
    /// Looks the newest set up on Spotify, one song after the other, and stops at the first error.
    fn match_picks(&mut self) {
        let left: Vec<(String, String)> = self.book.days.first().iter().flat_map(|d| &d.picks).filter(|p| !p.looked).map(|p| (p.title.clone(), p.artist.clone())).collect();
        if self.matching || left.is_empty() || !self.signed_in() {
            return;
        }
        self.matching = true;
        let (h, tx, e) = (self.http.clone(), self.tx.clone(), self.epoch);
        self.net.run(move || for (t, a) in left {
            let r = h.find(&t, &a);
            let stop = r.is_err();
            let _ = tx.send((e, Msg::Matched(t, a, r)));
            win::wake();
            if stop { break }
        });
    }

    fn open(&mut self, p: Pop) {
        if self.signed_in() {
            match p {
                Pop::Devices if !self.devices_busy => {
                    self.devices_busy = true;
                    self.ask(|h| h.devices(), Msg::Devices);
                }
                Pop::Queue => self.ask_queue(),
                Pop::Menu(ref m) => self.check_saved(m.t.uri.clone()),
                _ => {}
            }
        }
        self.pop = Some(p);
    }

    pub fn act(&mut self, a: Act) {
        match a {
            Act::Go(v) => { self.pop = None; self.go(v) }
            Act::Back => {
                if self.immersive {
                    self.immersive = false;
                } else if let Some(v) = self.history.pop() {
                    self.view = v;
                }
            }
            Act::Play { tracks, at, context } => { self.play(tracks, at, context); }
            Act::PlayLiked { genre, first, mix } => {
                self.shuffle |= mix;
                if self.liked.error.is_some() { (self.liked.error, self.liked.loaded) = (None, !self.liked.items.is_empty()) }
                self.play_liked(genre, first);
            }
            Act::Jump(i) => self.jump(i),
            Act::Rise(i) => self.rise(i),
            Act::Unqueue(i) => self.drop_next(i),
            Act::InSpotify(id) => win::open(&if win::has_app("spotify") { format!("spotify:track:{id}") } else { format!("https://open.spotify.com/track/{id}") }),
            Act::PlayCard(c) => self.play_card(c),
            Act::Toggle => self.toggle(),
            Act::Next => self.skip(1),
            Act::Prev => self.skip(-1),
            Act::Seek(ms) => self.seek(ms),
            Act::Volume(v, done) => {
                self.volume = v.min(100);
                self.cfg.volume = self.volume;
                self.volume_to_synth();
                match &self.engine {
                    Engine::Soloist { s, .. } => s.volume(self.volume),
                    Engine::Connect if done => self.volume_due = Some(Instant::now() + Duration::from_millis(250)),
                    _ => {}
                }
            }
            Act::Shuffle => {
                self.shuffle = !self.shuffle;
                let (on, keep) = (self.shuffle, self.playing && !self.demo());
                if let Some(r) = &mut self.run {
                    r.reorder(on, keep);
                    return self.follow_up();
                }
                match &self.engine {
                    Engine::Soloist { s, .. } => s.shuffle(self.shuffle),
                    Engine::Connect => self.transport("PUT", format!("shuffle?state={}", self.shuffle)),
                    _ => {}
                }
            }
            Act::Repeat => {
                self.repeat = match self.repeat { Repeat::Off => Repeat::Context, Repeat::Context => Repeat::Track, Repeat::Track => Repeat::Off };
                match &self.engine {
                    Engine::Soloist { s, .. } => s.repeat(self.repeat),
                    Engine::Connect => self.transport("PUT", format!("repeat?state={}", match self.repeat { Repeat::Off => "off", Repeat::Context => "context", Repeat::Track => "track" })),
                    _ => {}
                }
            }
            Act::Heart(uri, t) => {
                let was = self.saved.get(&uri).copied().unwrap_or(false);
                self.saved.insert(uri.clone(), !was);
                if let Some(t) = t && self.liked.loaded {
                    self.liked.items.retain(|x| x.uri != uri);
                    if !was { self.liked.items.insert(0, t) }
                    self.liked.total = if was { self.liked.total.saturating_sub(1) } else { self.liked.total + 1 };
                }
                if self.signed_in() {
                    let u = uri.clone();
                    self.ask(move |h| h.keep(&uri, !was), move |r| Msg::Kept(u, was, r));
                }
            }
            Act::Enqueue(t) => self.enqueue(t),
            Act::Viz(i) => { self.cfg.viz = i % crate::gfx::VIZ_COUNT; self.cfg.save() }
            Act::Immersive(on) => { self.immersive = on && self.now.is_some(); self.pop = None }
            Act::Open(p) => if self.pop.as_ref() == Some(&p) { self.pop = None } else { self.open(p) },
            // A song's menu in the queue closes first, then the queue.
            Act::Close => match self.pop.take() {
                Some(Pop::Menu(m)) if m.queue.is_some() => self.open(Pop::Queue),
                _ => {}
            },
            Act::Look(id) => self.look_into(id),
            Act::Put { list, track, on } => self.put(list, *track, on, None),
            Act::MakeList(n, t) => self.make_list(&n, *t),
            Act::Undo => self.undo(),
            Act::Leave => self.ask_leave(),
            Act::NoLeave => self.lists.stop(),
            Act::Device(d) => {
                self.pop = None;
                let play = self.playing;
                self.device = d.name.clone();
                for x in &mut self.devices { x.active = x.id == d.id }
                if d.name == soloist::NAME { self.unpark() } else { self.park() }
                if let Some(w) = self.take_want() {
                    // They wanted this song, and picked somewhere else to hear it.
                    return self.begin(w);
                }
                self.ask(move |h| h.transfer(&d.id, play), Msg::Did);
                self.poll_at = Some(Instant::now() + Duration::from_millis(1200));
            }
            Act::More(v) => self.load(&v),
            Act::MorePlaylists => self.more_playlists(),
            Act::Retry(v) => {
                match &v {
                    View::Home => {
                        for f in [&mut self.recent, &mut self.top_tracks, &mut self.liked] { (f.error, f.loaded) = (None, !f.items.is_empty()) }
                        for f in [&mut self.top_artists, &mut self.albums] { (f.error, f.loaded) = (None, !f.items.is_empty()) }
                        for d in self.details.values_mut().filter(|d| d.tracks.error.is_some() || d.albums.error.is_some()) {
                            (d.tracks.error, d.tracks.loaded) = (None, !d.tracks.items.is_empty());
                            (d.albums.error, d.albums.loaded) = (None, !d.albums.items.is_empty());
                        }
                    }
                    View::Liked => { self.liked.error = None; self.liked.loaded = !self.liked.items.is_empty() }
                    View::Albums => { self.albums.error = None; self.albums.loaded = !self.albums.items.is_empty() }
                    View::Artists => { self.artists.error = None; self.artists.loaded = !self.artists.items.is_empty() }
                    View::Detail(k, id) => if let Some(d) = self.details.get_mut(&(*k, id.clone())) {
                        (d.tracks.error, d.albums.error) = (None, None);
                        d.tracks.loaded = !d.tracks.items.is_empty();
                        d.albums.loaded = !d.albums.items.is_empty();
                    },
                    View::Search => { self.search_error = None; self.searching = true; self.search_due = Some(Instant::now()) }
                    _ => {}
                }
                self.playlists.error = None;
                self.load(&v);
            }
            Act::Query(q) => {
                self.query = q;
                self.search_error = None;
                if self.query.trim().is_empty() {
                    (self.found, self.search_due, self.searching) = (None, None, false);
                } else {
                    // Wait for a pause in typing: every search counts against the user's daily allowance.
                    let wait = if self.demo() { 60 } else { 380 };
                    (self.search_due, self.searching) = (Some(Instant::now() + Duration::from_millis(wait)), true);
                    if self.view != View::Search { self.go(View::Search) }
                }
            }
            Act::SignIn(id) => self.sign_in(id),
            Act::CancelSignIn => { self.cancel.store(true, Ordering::Relaxed); self.account = Account::Out }
            // Leaving demo mode returns to a saved session if there is one.
            Act::SignOut if self.demo() && self.http.signed_in() => { self.reset(); self.start(false) }
            Act::SignOut => self.sign_out(),
            Act::Demo => self.enter_demo(),
            Act::PickSoloist => if let Some(p) = win::pick_soloist() {
                self.cfg.soloist = p;
                self.cfg.save();
                self.start_soloist();
            },
            Act::StartSoloist => self.start_soloist(),
            Act::AskSoloKey(on) => (self.rekey, self.rekey_error) = (on, None),
            Act::SoloKey(k) => {
                let k = k.trim();
                match soloist::check_key(k, &self.cfg.client_id) {
                    _ if self.rekey_busy => {}
                    Err(e) => self.rekey_error = Some(e.into()),
                    Ok(()) => { self.rekey_error = None; self.start_soloist_with(Some(k.into())) }
                }
            }
            Act::UseSoloist(on) => {
                self.cfg.use_soloist = on;
                self.cfg.save();
                if on { self.start_soloist() } else if self.signed_in() {
                    self.solo_gen += 1;
                    (self.rekey, self.rekey_busy, self.rekey_error) = (false, false, None);
                    (self.parked, self.want, self.guide_at) = (None, None, None);
                    (self.solo, self.engine, self.poll_at) = (Solo::Off, Engine::Connect, Some(Instant::now()));
                }
            }
            Act::Fps(f) => { self.cfg.fps = f; self.cfg.save() }
            Act::Quality(q) => { self.cfg.quality = q; self.cfg.save() }
            Act::Frost(f) => { self.cfg.frost = f; self.cfg.save() }
            Act::Url(u) => win::open(&u),
            Act::Copy(s, note) => { win::copy(&s); self.say(note) }
            Act::Arrange(h) => {
                self.cfg.home = h;
                self.cfg.save();
                self.fetch_pins();
                self.load(&View::Home);
            }
            Act::Pin(k, id) => {
                let on = !self.pinned(k, &id);
                let what = What::Pin(k, id);
                if on { self.cfg.home.push(Module { what, size: Size::Half }) } else { self.cfg.home.retain(|m| m.what != what) }
                self.cfg.save();
                self.say(if on { "Pinned to Home" } else { "Removed from Home" });
            }
            Act::ClaudeKey(k) => {
                let k = k.trim().to_string();
                if self.key_busy {
                } else if !k.starts_with("sk-ant-") || k.len() < 20 || k.contains(char::is_whitespace) {
                    self.key_error = Some("Claude API keys start with “sk-ant-”. Copy the whole key from the Claude Console.".into());
                } else {
                    (self.key_busy, self.key_error) = (true, None);
                    let (c, tx) = (self.claude.clone(), self.tx.clone());
                    std::thread::spawn(move || {
                        let r = c.check(&k);
                        let _ = tx.send((u32::MAX, Msg::ClaudeKey(k, r)));
                        win::wake();
                    });
                }
            }
            Act::ForgetKey => {
                claude::save_key(None);
                (self.claude_key, self.pick_error) = (None, None);
                self.say("API key removed from this PC");
            }
            Act::ClaudeModel(i) => { self.cfg.model = i.min(claude::MODELS.len() - 1); self.cfg.save() }
            Act::Daily(on) => { self.cfg.daily = on; self.cfg.save(); self.day_check = Instant::now() }
            Act::Taste(t) => {
                self.book.taste = t;
                if !self.demo() { self.book.save() }
            }
            Act::NewPicks if self.demo() => self.say("These are sample picks. Connect Spotify to get your own"),
            Act::NewPicks => self.pick(),
            Act::Judge { day, pick, verdict } => {
                if let Some(p) = self.book.days.get_mut(day).and_then(|d| d.picks.get_mut(pick)) {
                    p.verdict = if p.verdict == verdict { Verdict::None } else { verdict };
                    if !self.demo() { self.book.save() }
                }
            }
        }
    }
}

fn picture(h: &Http, url: &str, size: u32) -> Option<Vec<u8>> {
    if let Some(n) = url.strip_prefix("demo:") {
        return Some(demo::paint(n.parse().ok()?, size));
    }
    // Two tries: covers come from a CDN that occasionally drops a connection.
    let b = h.image(url).or_else(|_| h.image(url)).ok()?;
    crate::gfx::capture::decode_square(&b, size).ok()
}
