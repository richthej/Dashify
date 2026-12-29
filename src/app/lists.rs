//! Putting songs into your playlists and taking them out.
use super::*;

/// Playlists longer than this are only read when a song is about to go in.
const SHORT: u32 = 300;

#[derive(Default)]
pub struct Lists {
    /// The songs in a playlist, and when they were read.
    held: HashMap<String, (HashSet<String>, Instant)>,
    /// Playlists that were asked for their songs. One that failed stays, so it isn't asked again and again.
    asked: HashSet<String>,
    /// Songs on their way in or out, as (playlist, song).
    moving: HashSet<(String, String)>,
    making: bool,
    /// Whether Spotify lets this sign-in change playlists.
    pub allowed: bool,
    /// Waiting for a yes in the browser. Set to stop waiting.
    grant: Option<Arc<AtomicBool>>,
    pub refused: Option<String>,
    pub undo: Option<Undo>,
}
/// The last song taken out, and where it was.
#[derive(Clone, Debug)]
pub struct Undo {
    list: String,
    track: Track,
    at: Option<usize>,
}
/// What came of putting a song in: whether it had to be, and the songs seen while checking.
pub struct Put {
    pub new: bool,
    pub seen: Option<HashSet<String>>,
}

impl Lists {
    pub fn granting(&self) -> bool { self.grant.is_some() }
    pub fn making(&self) -> bool { self.making }
    pub fn moving(&self, list: &str, uri: &str) -> bool { self.moving.iter().any(|m| m.0 == list && m.1 == uri) }
    pub fn stop(&mut self) {
        if let Some(g) = self.grant.take() { g.store(true, Ordering::Relaxed) }
    }
}

impl App {
    /// Songs from your own files can't be put into playlists from here.
    pub fn listable(&self, t: &Track) -> bool {
        !t.local && (self.demo() || t.uri.starts_with("spotify:track:"))
    }
    pub fn may_edit(&self) -> bool {
        self.demo() || self.lists.allowed
    }
    /// Whether a playlist has a song, if that is known.
    pub fn holds(&self, list: &str, uri: &str) -> Option<bool> {
        if let Some(d) = self.details.get(&(Kind::Playlist, list.to_string())) && d.tracks.loaded {
            if d.tracks.items.iter().any(|t| t.uri == uri) { return Some(true) }
            if d.tracks.next.is_none() && d.tracks.error.is_none() { return Some(false) }
        }
        if self.demo() { return Some(demo::detail(Kind::Playlist, list).is_some_and(|d| d.1.iter().any(|t| t.uri == uri))) }
        self.lists.held.get(list).filter(|h| h.1.elapsed() < Duration::from_secs(600)).map(|h| h.0.contains(uri))
    }
    /// Whether a playlist on screen should be asked for its songs.
    pub fn curious(&self, c: &Card, uri: &str) -> bool {
        c.total <= SHORT && !self.lists.asked.contains(&c.id) && self.holds(&c.id, uri).is_none()
    }
    pub(super) fn look_into(&mut self, id: String) {
        if !self.signed_in() || !self.lists.asked.insert(id.clone()) { return }
        if self.playlists.items.iter().any(|c| c.id == id && c.total == 0) {
            self.lists.held.insert(id, (HashSet::new(), Instant::now()));
            return;
        }
        let i = id.clone();
        self.ask(move |h| h.members(&i), move |r| Msg::Held(id, r));
    }
    pub(super) fn looked(&mut self, id: String, r: Res<Option<HashSet<String>>>) {
        match r {
            Ok(Some(s)) => {
                self.lists.asked.remove(&id);
                // An answer from before a change that is still on its way would be out of date.
                if !self.lists.moving.iter().any(|m| m.0 == id) { self.lists.held.insert(id, (s, Instant::now())); }
            }
            Err(ApiError::SignedOut) => self.fail(ApiError::SignedOut),
            // Only the mark is missing then, and pressing the playlist still works.
            _ => {}
        }
    }

    /// Puts a song into a playlist, at the end unless a place is given, or takes it out.
    pub(super) fn put(&mut self, list: String, t: Track, on: bool, at: Option<usize>) {
        if !self.listable(&t) { return }
        if self.demo() {
            self.demo_page(&list);
            let new = !on || self.holds(&list, &t.uri) != Some(true);
            return self.put_done(list, t, on, at, Ok(Put { new, seen: None }));
        }
        if !self.signed_in() || !self.lists.moving.insert((list.clone(), t.uri.clone())) { return }
        let known = self.holds(&list, &t.uri);
        let (l, u) = (list.clone(), t.uri.clone());
        self.ask(move |h| {
            if !on { return h.unlist(&l, &u).map(|_| Put { new: true, seen: None }) }
            // Spotify takes the same song twice without a word, so look first.
            let mut seen = None;
            if known == Some(true) { return Ok(Put { new: false, seen }) }
            if known.is_none() {
                seen = match h.members(&l) { Ok(s) => s, Err(ApiError::Hidden(_)) => None, Err(e) => return Err(e) };
                if seen.as_ref().is_some_and(|s| s.contains(&u)) { return Ok(Put { new: false, seen }) }
            }
            h.enlist(&l, &u, at).map(|_| Put { new: true, seen })
        }, move |r| Msg::Put { list, track: Box::new(t), on, at, r });
    }
    pub(super) fn put_done(&mut self, list: String, t: Track, on: bool, at: Option<usize>, r: Res<Put>) {
        self.lists.moving.remove(&(list.clone(), t.uri.clone()));
        let p = match r {
            Ok(p) => p,
            Err(e) => return self.not_put(e, &t),
        };
        let name = self.list_card(&list).map(|c| c.name.clone()).unwrap_or("the playlist".into());
        if let Some(s) = p.seen { self.lists.held.insert(list.clone(), (s, Instant::now())); }
        if let Some(h) = self.lists.held.get_mut(&list) {
            if on { h.0.insert(t.uri.clone()); } else { h.0.remove(&t.uri); }
        }
        if !p.new { return self.say(format!("{} is already in {name}", t.name)) }

        let (mut n, mut was) = (1, None);
        if let Some(d) = self.details.get_mut(&(Kind::Playlist, list.clone())) && d.tracks.loaded {
            let f = &mut d.tracks;
            let before = f.items.len();
            if on {
                match at {
                    Some(i) if i <= before => f.items.insert(i, t.clone()),
                    _ if f.next.is_none() => f.items.push(t.clone()),
                    _ => {}
                }
            } else {
                was = f.items.iter().position(|x| x.uri == t.uri);
                f.items.retain(|x| x.uri != t.uri);
                n = (before - f.items.len()).max(1) as u32;
            }
            // The songs not loaded yet moved along with the ones that are.
            let by = f.items.len() as i64 - before as i64;
            if let Some(x) = f.next.as_ref().and_then(|x| x.parse::<i64>().ok()) { f.next = Some((x + by).max(0).to_string()) }
            f.total = if on { f.total + 1 } else { f.total.saturating_sub(n) };
        }
        let count = |c: &mut Card| c.total = if on { c.total + 1 } else { c.total.saturating_sub(n) };
        self.playlists.items.iter_mut().filter(|c| c.id == list).for_each(count);
        if let Some(c) = self.details.get_mut(&(Kind::Playlist, list.clone())).and_then(|d| d.card.as_mut()) { count(c) }
        self.say(if on { format!("Added {} to {name}", t.name) } else { format!("Removed {} from {name}", t.name) });
        if !on { self.lists.undo = Some(Undo { list, track: t, at: was }) }
    }
    fn not_put(&mut self, e: ApiError, t: &Track) {
        match e {
            // A sign-in from before Dashify could change playlists, or one that was taken back.
            ApiError::Hidden(m) if m.to_lowercase().contains("scope") => {
                self.lists.allowed = false;
                if !matches!(self.pop, Some(Pop::AddTo(..))) { self.pop = Some(Pop::AddTo(Box::new(t.clone()), (f32::MAX, f32::MAX))) }
            }
            ApiError::Hidden(_) => self.say("Spotify doesn't let you change that playlist"),
            e => self.fail(e),
        }
    }
    pub(super) fn undo(&mut self) {
        if let Some(u) = self.lists.undo.take() { self.put(u.list, u.track, true, u.at) }
    }

    /// A new private playlist that starts with one song.
    pub(super) fn make_list(&mut self, name: &str, t: Track) {
        let name: String = name.trim().chars().take(100).collect();
        if name.is_empty() || self.lists.making || !self.listable(&t) { return }
        if self.demo() {
            let id = format!("own{}", self.playlists.items.len());
            let c = Card { kind: Kind::Playlist, uri: format!("demo:playlist:{id}"), id, name, sub: "Playlist".into(), cover: String::new(), total: 0, mine: true };
            return self.list_made(t, Ok((c, None)));
        }
        if !self.signed_in() { return }
        self.lists.making = true;
        let (me, u) = (self.me(), t.uri.clone());
        self.ask(move |h| {
            let c = h.new_list(&name, &me)?;
            let e = h.enlist(&c.id, &u, None).err();
            Ok((c, e))
        }, move |r| Msg::Made(Box::new(t), r));
    }
    pub(super) fn list_made(&mut self, t: Track, r: Res<(Card, Option<ApiError>)>) {
        self.lists.making = false;
        let (mut c, e) = match r { Ok(x) => x, Err(e) => return self.not_put(e, &t) };
        c.total = e.is_none() as u32;
        if self.playlists.loaded {
            self.playlists.items.insert(0, c.clone());
            self.playlists.total += 1;
            if let Some(x) = self.playlists.next.as_ref().and_then(|x| x.parse::<u32>().ok()) { self.playlists.next = Some((x + 1).to_string()) }
        }
        let songs: Vec<Track> = if e.is_none() { vec![t.clone()] } else { vec![] };
        self.lists.held.insert(c.id.clone(), (songs.iter().map(|t| t.uri.clone()).collect(), Instant::now()));
        self.saved.insert(c.uri.clone(), true);
        let name = c.name.clone();
        self.details.insert((Kind::Playlist, c.id.clone()), Detail { card: Some(c), tracks: Feed::full(songs), ..Default::default() });
        match e {
            None => self.say(format!("Made {name} with {}", t.name)),
            Some(e) => { self.say(format!("Made {name}, but the song didn't go in")); if e == ApiError::SignedOut { self.fail(e) } }
        }
    }

    // ---- permission ----
    /// Asks Spotify, in the browser, for leave to change playlists. The current sign-in stays as it is.
    pub(super) fn ask_leave(&mut self) {
        if !self.signed_in() || self.lists.granting() { return }
        self.lists.refused = None;
        let a = match auth::begin(&self.http.accounts, &self.cfg.client_id) {
            Ok(a) => a,
            Err(e) => { self.lists.refused = Some(format!("Couldn't open a local port for the sign-in: {e}")); return }
        };
        win::open(&a.url);
        let stop = Arc::new(AtomicBool::new(false));
        self.lists.grant = Some(stop.clone());
        let (h, tx, e, me) = (self.http.clone(), self.tx.clone(), self.epoch, self.me());
        #[cfg(test)]
        self.asked_leave.lock().unwrap().replace(a.url.clone());
        std::thread::spawn(move || {
            let r = auth::finish(&h, a, &stop).and_then(|t| {
                // The browser may be signed in to somebody else's Spotify.
                let other = Http::new(&h.api, &h.accounts);
                other.set_tokens(Some(t.clone()));
                let same = me.is_empty() || other.me()?.id == me;
                if same { Ok(t) } else { Err(ApiError::Other("Your browser is signed in to a different Spotify account. Switch to the one you use here, then try again.".into())) }
            });
            // Whoever stopped waiting doesn't need to hear about it.
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.send((e, Msg::Granted(r)));
                win::wake();
            }
        });
    }
    pub(super) fn granted(&mut self, r: Res<auth::Tokens>) {
        self.lists.grant = None;
        match r {
            Ok(t) => {
                self.lists.allowed = t.edits_lists();
                self.http.set_tokens(Some(t));
                if self.lists.allowed { self.say("Dashify can now change your playlists") } else { self.lists.refused = Some("Spotify didn't give permission to change playlists.".into()) }
            }
            Err(e) => self.lists.refused = Some(e.to_string()),
        }
    }

    fn list_card(&self, id: &str) -> Option<&Card> {
        self.playlists.items.iter().find(|c| c.id == id).or_else(|| self.details.get(&(Kind::Playlist, id.to_string())).and_then(|d| d.card.as_ref()))
    }
    /// Whether a playlist is one you can change.
    pub fn yours(&self, id: &str) -> bool {
        self.list_card(id).is_some_and(|c| c.mine)
    }
    /// Demo playlists can be changed too, so a page that was made once is kept.
    fn demo_page(&mut self, id: &str) {
        let key = (Kind::Playlist, id.to_string());
        if !self.details.contains_key(&key) && let Some((c, t, a)) = demo::detail(Kind::Playlist, id) {
            self.details.insert(key, Detail { card: Some(c), tracks: Feed::full(t), albums: Feed::full(a) });
        }
    }
}
