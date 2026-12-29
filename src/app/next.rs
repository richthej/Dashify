//! What plays next. Spotify can only add a song to the end of its own queue: it can't move one,
//! take one out, or tell it to wait. So songs the listener puts first are kept here, and Spotify
//! gets each one shortly before its turn. Until then their order is free to change.
use super::*;
use crate::run::same;

/// How long before the end of a song Spotify gets the next one: on this PC, and on other devices,
/// where news takes longer.
const HERE: u32 = 12_000;
const ELSEWHERE: u32 = 25_000;

struct Held {
    t: Track,
    /// It came from further down what is playing, and wasn't added.
    moved: bool,
}

/// Requests can be answered out of turn. An answer from before the latest one is old news.
#[derive(Default)]
pub struct Order {
    asked: u32,
    heard: u32,
}
impl Order {
    pub(super) fn ask(&mut self) -> u32 {
        self.asked += 1;
        self.asked
    }
    pub(super) fn is_news(&mut self, n: u32) -> bool {
        let new = n >= self.heard;
        if new { self.heard = n }
        new
    }
    /// Whatever was asked until now is out of date.
    fn restart(&mut self) {
        self.heard = self.asked + 1;
    }
}

#[derive(Default)]
pub struct Ahead {
    held: Vec<Held>,
    /// How many of those, from the first, Spotify already has.
    passed: usize,
    passed_at: Option<Instant>,
    /// Spotify refused one: not before then.
    wait: Option<Instant>,
    /// Songs that were taken out, or moved up in an album or playlist. Spotify still has them in
    /// their old places, and is told to skip them there.
    moved: Vec<String>,
    /// One of those just left Spotify's queue, so it is about to play.
    gone: Option<String>,
    /// This one is being skipped. News from before that may still name it.
    over: Option<(String, Instant)>,
    /// Skip ahead this many songs, once Spotify has this one.
    hop: Option<(usize, String, Instant)>,
    /// One of the songs kept here is on, in between what else was playing.
    pub(super) on: bool,
    /// How many songs at the start of Spotify's queue somebody added there.
    pub(super) queued: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    /// In Spotify's queue, at this place.
    Spotify(usize),
    Held(usize),
    /// On the list Dashify keeps.
    List(usize),
}

/// The songs still to come, without copying a list that can be thousands long.
pub struct NextUp<'a> {
    first: Vec<(Spot, &'a Track)>,
    run: Option<&'a Run>,
    /// This many are with Spotify already and can't be overtaken.
    fixed: usize,
    demo: bool,
}
impl<'a> NextUp<'a> {
    pub fn len(&self) -> usize {
        self.first.len() + self.run.map_or(0, Run::left)
    }
    pub fn get(&self, i: usize) -> Option<&'a Track> {
        match self.first.get(i) {
            Some(t) => Some(t.1),
            None => self.run.and_then(|r| r.get(r.at + 1 + i - self.first.len())),
        }
    }
    fn spot(&self, i: usize) -> Option<Spot> {
        match self.first.get(i) {
            Some(t) => Some(t.0),
            None => self.run.map(|r| Spot::List(r.at + 1 + i - self.first.len())).filter(|_| i < self.len()),
        }
    }
    /// The whole list is known, not just the part Spotify tells.
    pub fn whole(&self) -> bool {
        self.run.is_some()
    }
    /// Whether the `i`th song can be taken out.
    pub fn can_drop(&self, i: usize) -> bool {
        i >= self.fixed && i < self.len()
    }
    /// Whether the `i`th song could play sooner.
    pub fn can_rise(&self, i: usize) -> bool {
        i > self.fixed && self.get(i).is_some_and(|t| self.demo || addable(t))
    }
}
/// Spotify only queues what it has itself, not files on a PC.
pub fn addable(t: &Track) -> bool {
    !t.local && (t.uri.starts_with("spotify:track:") || t.uri.starts_with("spotify:episode:"))
}

impl App {
    /// What plays next: songs already in Spotify's queue, those kept here, then the rest.
    pub fn next_up(&self) -> NextUp<'_> {
        let a = &self.ahead;
        let (theirs, queued) = match &self.run {
            Some(r) => { let n = r.before(&self.queue); (&self.queue[..n], n) }
            None => (&self.queue[..], a.queued),
        };
        // Spotify's queue also shows what it was given from here, and what was moved away.
        let mut given: Vec<&Track> = a.held[..a.passed].iter().map(|h| &h.t).collect();
        let mut moved: Vec<&String> = a.moved.iter().collect();
        let (mut first, mut rest) = (vec![], vec![]);
        for (i, t) in theirs.iter().enumerate() {
            if let Some(k) = given.iter().position(|g| same(g, t)) {
                given.swap_remove(k);
            } else if i < queued {
                first.push((Spot::Spotify(i), t));
            } else if let Some(k) = moved.iter().position(|m| **m == t.uri) {
                moved.swap_remove(k);
            } else {
                rest.push((Spot::Spotify(i), t));
            }
        }
        let fixed = first.len() + a.passed;
        first.extend(a.held.iter().enumerate().map(|(i, h)| (Spot::Held(i), &h.t)));
        first.extend(rest);
        NextUp { first, run: self.run.as_ref(), fixed, demo: self.demo() }
    }
    /// Moves the `i`th song of `next_up` to the top.
    pub(super) fn rise(&mut self, i: usize) {
        let next = self.next_up();
        let (true, Some(spot), Some(t)) = (next.can_rise(i), next.spot(i), next.get(i).cloned()) else { return };
        let after = next.fixed.checked_sub(1).and_then(|k| next.get(k)).map(|t| t.name.clone());
        let name = t.name.clone();
        let h = match spot {
            Spot::Held(j) => self.ahead.held.remove(j),
            Spot::List(at) => {
                if let Some(r) = &mut self.run { r.take(at) }
                Held { t, moved: true }
            }
            Spot::Spotify(_) => {
                self.ahead.moved.push(t.uri.clone());
                Held { t, moved: true }
            }
        };
        self.ahead.held.insert(self.ahead.passed, h);
        self.say(match after { None => format!("{name} plays next"), Some(a) => format!("{name} plays after {a}, which is already lined up") });
    }
    /// Takes the `i`th song of `next_up` out of the queue.
    pub(super) fn drop_next(&mut self, i: usize) {
        let next = self.next_up();
        let (true, Some(spot), Some(t), fixed) = (next.can_drop(i), next.spot(i), next.get(i).cloned(), next.fixed) else { return };
        match spot {
            // If it was moved up, Spotify still skips it in its old place.
            Spot::Held(j) => { self.ahead.held.remove(j); }
            Spot::List(_) | Spot::Spotify(_) => {
                if let (Spot::List(at), Some(r)) = (spot, &mut self.run) { r.take(at) }
                self.ahead.moved.push(t.uri.clone());
            }
        }
        // Spotify has the song lined up. The one after it goes to the queue in time, which plays first,
        // so the music needn't be interrupted.
        if !self.demo() && fixed == 0 && self.ahead.held.is_empty() && let Some(r) = &mut self.run && r.at_end_of_piece() && let Some(t) = r.next().cloned() {
            r.take(r.at + 1);
            self.ahead.held.push(Held { t, moved: true });
        }
        self.say(format!("Removed {} from the queue", t.name));
    }
    pub(super) fn enqueue(&mut self, t: Track) {
        if !self.demo() && !addable(&t) { return self.say("Spotify can't add that to the queue") }
        self.say(format!("Added {} to the queue", t.name));
        self.ahead.held.push(Held { t, moved: false });
        // With no song on, there is no end to wait for.
        if self.now.is_none() { self.pass() }
    }
    /// Skips ahead to the `i`th song of `next_up`.
    pub(super) fn jump(&mut self, i: usize) {
        if self.unlinked() {
            return self.hold(None);
        }
        let next = self.next_up();
        let (Some(spot), Some(t), fixed) = (next.spot(i), next.get(i).cloned(), next.fixed) else { return };
        match spot {
            Spot::List(at) => self.run_from(at, None),
            Spot::Held(j) if j < self.ahead.passed => self.nexts(i + 1),
            Spot::Held(j) => {
                // The ones before it are skipped.
                let p = self.ahead.passed;
                self.forget(p..j);
                if self.demo() { self.demo_step(1) } else { self.pass_and_skip(fixed + 1) }
            }
            Spot::Spotify(k) => {
                self.ahead.moved.retain(|m| !self.queue[..k].iter().any(|q| q.uri == *m));
                let unseen = self.ahead.held[..self.ahead.passed].iter().filter(|h| !self.queue[..k].iter().any(|q| same(q, &h.t))).count();
                if i < fixed || k < 10 {
                    // One by one, so that everything behind it stays as it is.
                    self.nexts(if i < fixed { k + 1 } else { k + 1 + unseen });
                } else if self.context.starts_with("spotify:playlist:") || self.context.starts_with("spotify:album:") {
                    let (c, keep) = (self.context.clone(), std::mem::take(&mut self.ahead));
                    self.play(vec![t], 0, Some(c));
                    self.ahead = Ahead { on: false, hop: None, queued: 0, ..keep };
                } else {
                    let next = self.next_up();
                    let from = fixed + self.ahead.held.len() - self.ahead.passed;
                    let songs = (from..next.len()).filter_map(|i| next.get(i).cloned()).collect();
                    self.queue.clear();
                    self.gather = None;
                    self.ahead.moved.clear();
                    self.begin_run(Run::new(songs, i - from, false), None);
                }
            }
        }
    }
    /// Before the next button: whether it leads to a song that is kept here. If so, goes there.
    pub(super) fn skip_to_held(&mut self) -> bool {
        let go = self.next_up().fixed == 0 && !self.ahead.held.is_empty();
        if go { self.pass_and_skip(1) }
        go
    }
    /// Songs were moved up in an album or playlist, so what Spotify comes to next matters.
    pub(super) fn has_moved(&self) -> bool {
        !self.ahead.moved.is_empty()
    }
    /// Whether the next song is in Spotify's own queue, which it plays before anything else.
    pub(super) fn lined_up(&self) -> bool {
        self.next_up().fixed > 0
    }
    pub fn has_held(&self) -> bool {
        !self.ahead.held.is_empty()
    }
    /// Takes the first song that is kept here, for the demo, which has no Spotify to ask.
    pub(super) fn take_held(&mut self) -> Option<Track> {
        let t = self.ahead.held.first()?.t.clone();
        self.forget(0..1);
        self.ahead.on = true;
        Some(t)
    }
    fn nexts(&mut self, n: usize) {
        match &self.engine {
            Engine::Soloist { s, .. } => (0..n).for_each(|_| s.next()),
            Engine::Connect => {
                self.skips += 1;
                self.ask(move |h| (0..n).try_for_each(|_| h.transport("POST", "next")), Msg::Skipped)
            }
            _ => {}
        }
        self.poll_at = self.poll_at.map(|_| Instant::now() + Duration::from_millis(600));
    }

    /// Another device was told to skip ahead: what it said before no longer counts.
    pub(super) fn skipped(&mut self) {
        self.skips = self.skips.saturating_sub(1);
        self.polls.restart();
        self.lists_heard.restart();
        if let Some(o) = &mut self.ahead.over { o.1 = Instant::now() }
        self.poll_at = self.poll_at.map(|_| Instant::now() + Duration::from_millis(300));
        if self.has_moved() || self.pop == Some(Pop::Queue) { self.ask_queue() }
    }

    // ---- handing over ----
    /// When Spotify should get the next song.
    fn pass_due(&self) -> Option<Instant> {
        let (a, t) = (&self.ahead, self.now.as_ref()?);
        let lead = match self.engine { Engine::Soloist { .. } => HERE, Engine::Connect => ELSEWHERE, _ => return None };
        // On repeat, this song comes again first.
        if a.held.is_empty() || a.passed > 0 || !self.playing || self.sending > 0 || self.repeat == Repeat::Track || self.unlinked() { return None }
        let left = t.ms.saturating_sub(self.position()).saturating_sub(lead);
        Some((Instant::now() + Duration::from_millis(left as u64)).max(self.settle).max(a.wait.unwrap_or(self.settle)))
    }
    /// When something is to be done here.
    pub(super) fn ahead_due(&self) -> Option<Instant> {
        self.pass_due().into_iter().chain(self.ahead.hop.as_ref().map(|h| h.2)).min()
    }
    pub(super) fn ahead_update(&mut self, now: Instant) {
        if self.ahead.hop.as_ref().is_some_and(|h| h.2 <= now) && let Some(h) = self.ahead.hop.take() { self.nexts(h.0) }
        if self.pass_due().is_some_and(|t| t <= Instant::now()) { self.pass() }
    }
    fn mark(&mut self) -> Option<String> {
        let uri = self.ahead.held.get(self.ahead.passed)?.t.uri.clone();
        self.ahead.passed += 1;
        self.ahead.passed_at = Some(Instant::now());
        if let Some(r) = &mut self.run { r.queued(uri.clone()) }
        Some(uri)
    }
    /// The only song kept here is what Spotify comes to next by itself, so it needn't get it again.
    fn by_itself(&mut self) -> bool {
        let alone = self.run.is_none() && self.next_up().fixed == 0;
        let a = &mut self.ahead;
        let ([h], Some(q)) = (&a.held[..], self.queue.first()) else { return false };
        let Some(k) = a.moved.iter().position(|m| *m == h.t.uri) else { return false };
        let yes = alone && h.moved && q.uri == h.t.uri;
        if yes {
            a.moved.remove(k);
            a.held.clear();
        }
        yes
    }
    fn pass(&mut self) {
        if self.by_itself() { return }
        let Some(uri) = self.mark() else { return };
        match &self.engine {
            Engine::Soloist { s, .. } => s.enqueue(&uri),
            _ => { let u = uri.clone(); self.ask(move |h| h.enqueue(&u), move |r| Msg::Passed(uri, r)) }
        }
    }
    /// Gives Spotify the next song and skips `n` ahead, which leads to it.
    fn pass_and_skip(&mut self, n: usize) {
        if self.by_itself() { return self.nexts(n) }
        let Some(uri) = self.mark() else { return };
        if let Engine::Soloist { s, .. } = &self.engine {
            s.enqueue(&uri);
            self.ahead.hop = Some((n, uri, Instant::now() + Duration::from_millis(900)));
        } else {
            let u = uri.clone();
            self.ask(move |h| {
                h.enqueue(&u)?;
                // Spotify promises no order between the two, so the first gets a head start.
                std::thread::sleep(Duration::from_millis(400));
                let _ = (0..n).try_for_each(|_| h.transport("POST", "next"));
                Ok(())
            }, move |r| Msg::Passed(uri, r));
            self.settle = Instant::now() + Duration::from_millis(1200);
            self.poll_at = Some(Instant::now() + Duration::from_millis(1300));
        }
    }
    pub(super) fn not_passed(&mut self, uri: &str) {
        let a = &mut self.ahead;
        if let Some(j) = a.held[..a.passed].iter().rposition(|h| h.t.uri == uri) {
            // It is the last one that was given, except when Spotify answered out of turn.
            let h = a.held.remove(j);
            a.passed -= 1;
            a.held.insert(a.passed, h);
            a.wait = Some(Instant::now() + Duration::from_secs(5));
        }
        if let Some(r) = &mut self.run { r.unqueue(uri) }
    }

    // ---- news ----
    /// These are over, or skipped.
    fn forget(&mut self, which: std::ops::Range<usize>) {
        let a = &mut self.ahead;
        a.passed -= which.end.min(a.passed) - which.start.min(a.passed);
        for h in a.held.drain(which) {
            if let Some(r) = &mut self.run { r.done(&h.t.uri) }
        }
    }
    /// Another song started: whether it is one of those kept here.
    pub(super) fn held_started(&mut self, t: &Track) -> bool {
        let a = &mut self.ahead;
        a.gone = None;
        let uri = if let Some(j) = a.held[..a.passed].iter().position(|h| same(&h.t, t)) {
            let uri = a.held[j].t.uri.clone();
            self.forget(0..j + 1);
            uri
        } else if let Some(j) = a.held.iter().position(|h| h.moved && h.t.uri == t.uri) {
            // Spotify came to it in its old place first.
            if let Some(k) = a.moved.iter().position(|m| *m == t.uri) { a.moved.remove(k); }
            self.forget(j..j + 1);
            t.uri.clone()
        } else {
            return false;
        };
        if let Some(r) = &mut self.run { r.aside(&uri) }
        true
    }
    /// Spotify came to a song that was taken out, or was moved up and has been on: goes on to the next one.
    pub(super) fn already_heard(&mut self, t: &Track) -> bool {
        let a = &mut self.ahead;
        if a.held.iter().any(|h| h.t.uri == t.uri) { return false }
        if a.over.as_ref().is_some_and(|o| o.0 == t.uri && o.1.elapsed() < Duration::from_secs(3)) { return true }
        a.over = None;
        let Some(k) = a.moved.iter().position(|m| *m == t.uri) else { return false };
        let over = Some((t.uri.clone(), Instant::now()));
        if let Some(r) = &self.run {
            let to = r.at + 1;
            a.moved.remove(k);
            a.over = over;
            if !self.skip_to_held() { if to < self.run.as_ref().map_or(0, Run::len) { self.run_from(to, None) } else { self.nexts(1) } }
            return true;
        }
        let first = self.queue.first().is_some_and(|q| q.uri == t.uri);
        if !first && a.gone.as_ref() != Some(&t.uri) { return false }
        a.moved.remove(k);
        (a.gone, a.over) = (None, over);
        if first { self.queue.remove(0); }
        // More of them may follow right behind, one of which can be the song that was just on.
        let mut n = 1;
        while let Some(q) = self.queue.first() && !a.held.iter().any(|h| h.t.uri == q.uri) && let Some(k) = a.moved.iter().position(|m| *m == q.uri) {
            a.moved.remove(k);
            self.queue.remove(0);
            n += 1;
        }
        self.nexts(n);
        true
    }
    /// Compares with what Spotify says comes next, of which it was asked for the first `queued`.
    pub(super) fn compare(&mut self, q: &[Track], queued: usize) {
        self.ahead.queued = queued.min(q.len());
        let a = &mut self.ahead;
        if let Some(f) = self.queue.first() && self.run.is_none() && a.moved.contains(&f.uri) && q.first().is_none_or(|n| n.uri != f.uri) && self.now.as_ref().is_none_or(|n| n.uri != f.uri) {
            a.gone = Some(f.uri.clone());
        }
        if a.hop.as_ref().is_some_and(|h| q[..a.queued].iter().any(|t| t.uri == h.1)) && let Some(h) = a.hop.take() {
            return self.nexts(h.0);
        }
        // Given a while ago and no longer there: it played unnoticed or got lost. Giving it again could play it twice.
        if a.passed_at.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) && (q.len() < soloist::ANNOUNCED || a.queued < q.len()) {
            for j in (0..a.passed).rev() {
                let t = &self.ahead.held[j].t;
                if q.iter().any(|x| same(x, t)) { continue }
                let uri = t.uri.clone();
                self.ahead.moved.retain(|m| *m != uri);
                if let Some(r) = &mut self.run { r.unqueue(&uri) }
                self.forget(j..j + 1);
            }
        }
    }
    /// The song that is on left Spotify's queue.
    pub(super) fn left_queue(&mut self, uri: &str) {
        // A song that was moved up is in there twice, or only in its old place, where it still has to be skipped.
        let copies = self.queue.iter().filter(|q| q.uri == uri).count();
        let Some(i) = self.queue.iter().position(|q| q.uri == uri) else { return };
        if self.ahead.moved.iter().any(|m| m == uri) && copies == 1 && i >= self.ahead.queued && (i > 0 || self.ahead.on) { return }
        self.queue.remove(i);
        if i < self.ahead.queued { self.ahead.queued -= 1 }
    }
    /// Something else is about to play. Songs somebody added stay; those that were only moved belong to what was on.
    pub(super) fn fresh(&mut self) {
        let a = &mut self.ahead;
        let mut i = 0;
        a.held.retain(|h| { i += 1; i <= a.passed || !h.moved });
        *a = Ahead { held: std::mem::take(&mut a.held), passed: a.passed, passed_at: a.passed_at, ..Default::default() };
    }
    /// A new list knows which songs Spotify still has in its queue.
    pub(super) fn carry_over(&self, r: &mut Run) {
        for h in &self.ahead.held[..self.ahead.passed] { r.queued(h.t.uri.clone()) }
    }
    /// Dashify is closing. Another device plays on, so it gets the songs that were kept here.
    pub fn leave(&mut self) {
        if !matches!(self.engine, Engine::Connect) || self.now.is_none() { return }
        let left: Vec<String> = self.ahead.held.drain(self.ahead.passed..).take(20).map(|h| h.t.uri).collect();
        if left.is_empty() { return }
        let (h, (tx, rx)) = (self.http.clone(), channel());
        std::thread::spawn(move || {
            let _ = left.iter().try_for_each(|u| h.enqueue(u));
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_secs(4));
    }
}
