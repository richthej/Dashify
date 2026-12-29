//! The order a list of songs plays in, when Dashify decides it: Liked Songs, a genre, search
//! results. Spotify has no address for those and only takes a short list at a time, so the whole
//! order is kept here and handed over in pieces.
use crate::model::Track;
use std::hash::{BuildHasher, Hasher};
use std::ops::Range;

/// How many songs Spotify is given at once. It sets no official limit, but players have been
/// reported to stall on lists of about 180.
pub const PIECE: usize = 100;

#[derive(Default)]
pub struct Run {
    songs: Vec<Track>,
    /// Indexes into `songs`, in the order they play.
    order: Vec<usize>,
    /// Where in `order` the music is.
    pub at: usize,
    mixed: bool,
    /// The stretch of `order` Spotify was given last.
    given: Range<usize>,
    /// The order has changed since then.
    pub stale: bool,
    /// Songs in Spotify's queue, which play in between.
    extra: Vec<String>,
    /// Songs that were taken out to play sooner, and are still to come.
    taken: Vec<String>,
    /// Something that isn't on the list is playing.
    pub away: bool,
}

/// What a song that just started means for the list.
#[derive(Debug, PartialEq)]
pub enum Step {
    Same,
    /// The list went on, from this place.
    From(usize),
    Away,
}

/// All of `pool`: first `lead`, then the others shuffled.
fn mix(pool: impl Iterator<Item = usize>, lead: &[usize]) -> Vec<usize> {
    let mut o = lead.to_vec();
    o.extend(pool.filter(|i| !lead.contains(i)));
    let n = o.len();
    // Fisher-Yates over a small generator, seeded by the system.
    let mut s = random() | 1;
    for i in (lead.len() + 1..n).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        o.swap(i, lead.len() + (s % (i - lead.len() + 1) as u64) as usize);
    }
    o
}
pub fn random() -> u64 {
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}
/// Spotify may answer with another copy of the song than the one it was asked for.
pub fn same(a: &Track, b: &Track) -> bool {
    a.uri == b.uri || (a.name == b.name && !a.name.is_empty() && a.artists.first().map(|x| &x.name) == b.artists.first().map(|x| &x.name))
}

impl Run {
    /// Starts at `at`; the rest follows in order or `mixed`. Files on a PC are left out, because
    /// Spotify can't be asked for them.
    pub fn new(songs: Vec<Track>, at: usize, mixed: bool) -> Option<Self> {
        let skipped = songs[..at.min(songs.len())].iter().filter(|t| t.local).count();
        let songs: Vec<Track> = songs.into_iter().filter(|t| !t.local).collect();
        let at = at - skipped;
        (at < songs.len()).then(|| {
            let (order, at) = if mixed { (mix(0..songs.len(), &[at]), 0) } else { ((0..songs.len()).collect(), at) };
            Run { songs, order, at, mixed, ..Default::default() }
        })
    }
    /// Shuffled, but the first `lead` songs stay first.
    pub fn led(songs: Vec<Track>, lead: usize) -> Option<Self> {
        let mut r = Self::new(songs, 0, true)?;
        r.order = mix(0..r.songs.len(), &(0..lead.min(r.songs.len())).collect::<Vec<_>>());
        Some(r)
    }
    pub fn len(&self) -> usize {
        self.order.len()
    }
    pub fn get(&self, i: usize) -> Option<&Track> {
        self.order.get(i).map(|i| &self.songs[*i])
    }
    pub fn next(&self) -> Option<&Track> {
        self.get(self.at + 1)
    }
    /// How many songs are still to come.
    pub fn left(&self) -> usize {
        self.len().saturating_sub(self.at + 1)
    }
    /// Moves to `at` and returns what to ask Spotify for from there.
    pub fn give(&mut self, at: usize) -> Vec<String> {
        self.at = at.min(self.len().saturating_sub(1));
        self.given = self.at..(self.at + PIECE).min(self.len());
        (self.stale, self.away) = (false, false);
        self.order[self.given.clone()].iter().map(|i| self.songs[*i].uri.clone()).collect()
    }
    /// Spotify only took the song at `at`.
    pub fn alone(&mut self) {
        self.given = self.at..self.at + 1;
        self.stale = true;
    }
    /// Whether the song that is on is the last one Spotify has.
    pub fn at_end_of_piece(&self) -> bool {
        self.at + 1 >= self.given.end
    }
    pub fn at_start_of_piece(&self) -> bool {
        self.at <= self.given.start
    }
    /// The list ran out and Spotify began its last piece again.
    pub fn wrapped(&self, from: usize) -> bool {
        from + 1 == self.len() && self.at == self.given.start && self.at > 0
    }
    /// Finds the place of a song that just started.
    pub fn heard(&mut self, t: &Track) -> Step {
        let is = |i: usize| self.get(i).is_some_and(|x| same(x, t));
        if !self.away && is(self.at) {
            return Step::Same;
        }
        if self.extra.contains(&t.uri) {
            self.aside(&t.uri);
            return Step::Away;
        }
        // Only what Spotify was given can come up, so a song further down is no match.
        let to = if is(self.at + 1) { Some(self.at + 1) } else { self.given.clone().find(|i| is(*i)) };
        self.away = to.is_none();
        match to {
            Some(i) => Step::From(std::mem::replace(&mut self.at, i)),
            None => Step::Away,
        }
    }
    /// Whether what Spotify says comes next can still be this list.
    pub fn fits(&self, next: &[Track]) -> bool {
        next.iter().any(|t| self.next().is_some_and(|n| same(n, t)) || self.extra.contains(&t.uri))
    }
    /// How many of the songs Spotify says come next were put in between by somebody. Songs of the
    /// list itself don't count: Spotify may still be talking about an earlier order.
    pub fn before(&self, next: &[Track]) -> usize {
        let ours = |t: &Track| self.next().is_some_and(|n| same(n, t)) || (!self.extra.contains(&t.uri) && self.songs.iter().any(|s| s.uri == t.uri));
        next.iter().take_while(|t| !ours(t)).count()
    }
    /// Whether the music can have come here in one step from where it was.
    pub fn near(&self, t: &Track) -> bool {
        (self.at.saturating_sub(1)..self.at + 2).any(|i| self.get(i).is_some_and(|x| same(x, t))) || self.extra.contains(&t.uri)
    }
    pub fn queued(&mut self, uri: String) {
        self.extra.push(uri);
    }
    pub fn unqueue(&mut self, uri: &str) {
        if let Some(i) = self.extra.iter().position(|u| u == uri) { self.extra.remove(i); }
    }
    /// A song from outside the list is on. The list stays where it is.
    pub fn aside(&mut self, uri: &str) {
        self.unqueue(uri);
        self.away = true;
    }
    /// Like `give`, while the song `lead` from outside the list is on.
    pub fn lead_with(&mut self, lead: &str) -> Vec<String> {
        self.given = self.at..(self.at + PIECE).min(self.len());
        self.stale = false;
        std::iter::once(lead.to_string()).chain(self.order[self.given.clone()].iter().skip(1).map(|i| self.songs[*i].uri.clone())).collect()
    }
    /// Takes out a song that is still to come, to play it sooner. Spotify still has it in its old
    /// place, so what it was given only holds up to there.
    pub fn take(&mut self, i: usize) {
        if i <= self.at || i >= self.len() { return }
        self.taken.push(self.songs[self.order.remove(i)].uri.clone());
        self.given.end = self.given.end.min(i);
    }
    /// A song that was taken out has had its turn. It goes behind the music, for going back or around again.
    pub fn done(&mut self, uri: &str) {
        let Some(k) = self.taken.iter().position(|u| u == uri) else { return };
        self.taken.remove(k);
        let Some(s) = self.songs.iter().position(|t| t.uri == uri) else { return };
        self.order.insert(self.at, s);
        if self.given.start >= self.at { self.given.start += 1 }
        self.given.end += 1;
        self.at += 1;
    }
    /// Shuffles what is still to come, or puts it back in order. With `keep`, the very next song
    /// stays if Spotify already has it lined up.
    pub fn reorder(&mut self, mixed: bool, keep: bool) {
        let Some(&cur) = self.order.get(self.at) else { return };
        let next = self.order.get(self.at + 1).copied().filter(|_| keep && !self.at_end_of_piece());
        self.arrange(mixed, cur, next);
    }
    fn arrange(&mut self, mixed: bool, cur: usize, next: Option<usize>) {
        self.mixed = mixed;
        let pool: Vec<usize> = (0..self.songs.len()).filter(|i| !self.taken.contains(&self.songs[*i].uri)).collect();
        if mixed {
            self.order = mix(pool.into_iter(), &std::iter::once(cur).chain(next).collect::<Vec<_>>());
            self.at = 0;
        } else {
            self.order = pool.into_iter().filter(|i| Some(*i) != next).collect();
            self.at = self.order.iter().position(|i| *i == cur).unwrap_or(0);
            if let Some(n) = next { self.order.insert(self.at + 1, n) }
        }
        self.stale = true;
        self.given = self.at..self.at + 1 + next.is_some() as usize;
    }
    /// The complete list, once it is known. What is on, and what is next, stays.
    pub fn grow(&mut self, all: Vec<Track>, keep: bool) {
        let (Some(cur), next) = (self.get(self.at).cloned(), self.next().cloned()) else { return };
        let mut all: Vec<Track> = all.into_iter().filter(|t| !t.local).collect();
        for t in [Some(&cur), next.as_ref()].into_iter().flatten() {
            if !all.iter().any(|x| x.uri == t.uri) { all.push(t.clone()) }
        }
        let find = |t: &Track| all.iter().position(|x| x.uri == t.uri).unwrap_or(0);
        let (c, n) = (find(&cur), next.as_ref().map(find).filter(|_| keep && !self.at_end_of_piece()));
        // Still in the same places: only the end moved, so Spotify's piece is good.
        if !self.mixed && !self.stale && self.taken.is_empty() && self.len() <= all.len() && self.order.iter().enumerate().all(|(i, s)| all[i].uri == self.songs[*s].uri) {
            self.order = (0..all.len()).collect();
            self.songs = all;
            return;
        }
        self.songs = all;
        self.arrange(self.mixed, c, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn songs(n: usize) -> Vec<Track> {
        (0..n).map(|i| Track { uri: format!("u{i}"), name: format!("Song {i}"), ..Default::default() }).collect()
    }
    fn names(r: &Run) -> Vec<String> {
        (0..r.len()).map(|i| r.get(i).unwrap().uri.clone()).collect()
    }
    fn whole(r: &Run, n: usize) {
        let mut v = names(r);
        v.sort();
        let mut w: Vec<String> = songs(n).into_iter().map(|t| t.uri).collect();
        w.sort();
        assert_eq!(v, w, "every song once");
    }

    #[test]
    fn shuffling_covers_every_song_once() {
        for n in [1, 2, 3, 50, 2500] {
            let r = Run::new(songs(n), n / 2, true).unwrap();
            assert_eq!((r.at, r.get(0).unwrap().uri.clone(), r.left()), (0, format!("u{}", n / 2), n - 1));
            whole(&r, n);
        }
        // Evenly: over many shuffles, each song comes second about equally often.
        let mut seen = [0; 9];
        for _ in 0..9000 { seen[Run::new(songs(10), 0, true).unwrap().order[1] - 1] += 1 }
        assert!(seen.iter().all(|c| (800..1200).contains(c)), "{seen:?}");
        assert!(Run::new(vec![], 0, true).is_none());
    }

    #[test]
    fn files_on_a_pc_are_left_out() {
        let mut s = songs(5);
        (s[1].local, s[2].local) = (true, true);
        let r = Run::new(s.clone(), 3, false).unwrap();
        assert_eq!((r.at, r.get(r.at).unwrap().uri.as_str(), r.len()), (1, "u3", 3));
        assert_eq!(Run::new(s.clone(), 2, false).unwrap().get(1).unwrap().uri, "u3", "the next one plays instead");
        s[3].local = true;
        s[4].local = true;
        assert!(Run::new(s, 3, false).is_none());
    }

    #[test]
    fn pieces_follow_on_from_each_other() {
        let s = songs(250);
        let mut r = Run::new(s.clone(), 30, false).unwrap();
        let p = r.give(30);
        assert_eq!((p.len(), p[0].as_str(), p[99].as_str()), (PIECE, "u30", "u129"));
        assert_eq!(r.heard(&s[30]), Step::Same);
        assert_eq!(r.heard(&s[31]), Step::From(30));
        assert!(!r.at_end_of_piece());
        // A song Spotify wasn't given isn't on this list, whatever its name.
        assert_eq!((r.heard(&s[200]), r.away, r.at), (Step::Away, true, 31));
        assert_eq!((r.heard(&s[129]), r.away), (Step::From(31), false));
        assert!(r.at_end_of_piece());
        assert_eq!(r.give(129).len(), PIECE);
        assert_eq!(r.give(229).len(), 21);
        assert_eq!((r.heard(&s[249]), r.heard(&s[229])), (Step::From(229), Step::From(249)));
        assert!(r.wrapped(249));
    }

    #[test]
    fn queued_songs_play_in_between() {
        let s = songs(20);
        let mut r = Run::new(s.clone(), 0, false).unwrap();
        r.give(0);
        r.queued("u9".into());
        assert_eq!(r.before(&[s[9].clone(), s[1].clone(), s[2].clone()]), 1);
        assert_eq!(r.before(&[s[7].clone(), s[4].clone(), s[1].clone()]), 0, "an order from before");
        assert_eq!(r.before(&[songs(40)[33].clone(), s[1].clone()]), 1, "added on another device");
        assert!(r.near(&s[1]) && r.near(&s[9]) && !r.near(&s[5]));
        assert!(r.fits(&[s[9].clone()]) && !r.fits(&[s[15].clone()]));
        assert_eq!((r.heard(&s[9]), r.at), (Step::Away, 0), "it doesn't jump down the list");
        assert_eq!((r.heard(&s[1]), r.at, r.away), (Step::From(0), 1, false));
        // Another copy of the same song.
        let copy = Track { uri: "other".into(), ..s[2].clone() };
        assert_eq!(r.heard(&copy), Step::From(1));
    }

    #[test]
    fn shuffle_can_change_halfway() {
        let s = songs(300);
        let mut r = Run::new(s.clone(), 10, false).unwrap();
        r.give(10);
        r.reorder(true, true);
        assert_eq!((r.get(r.at).unwrap().uri.as_str(), r.next().unwrap().uri.as_str(), r.left()), ("u10", "u11", 299));
        assert!(r.stale);
        whole(&r, 300);
        assert_eq!(r.heard(&s[11]), Step::From(0));
        r.give(1);
        let next = r.next().unwrap().uri.clone();
        r.reorder(false, true);
        assert_eq!((r.get(r.at).unwrap().uri.as_str(), r.next().unwrap().uri.clone()), ("u11", next));
        whole(&r, 300);
        r.reorder(false, false);
        assert_eq!((names(&r)[..3].join(","), r.next().unwrap().uri.as_str()), ("u0,u1,u2".into(), "u12"));
    }

    #[test]
    fn songs_can_be_taken_out_and_come_back_behind() {
        let mut r = Run::new(songs(20), 5, false).unwrap();
        r.give(5);
        r.take(8);
        r.take(5);
        assert_eq!((r.len(), r.at, r.given.clone()), (19, 5, 5..8), "not the one that is on, and Spotify's piece holds up to there");
        // While it is out, no new order brings it back.
        r.reorder(true, true);
        r.reorder(false, false);
        assert!(!names(&r).contains(&"u8".into()));
        r.grow(songs(30), true);
        assert!(r.len() == 29 && !names(&r).contains(&"u8".into()));
        // It had its turn: behind the music, once.
        r.give(5);
        r.done("u8");
        r.done("u8");
        assert_eq!((r.at, r.get(5).unwrap().uri.as_str(), r.get(6).unwrap().uri.as_str(), r.given.clone()), (6, "u8", "u5", 6..30));
        whole(&r, 30);
        assert_eq!(r.lead_with("x")[..3], ["x", "u6", "u7"]);
        assert!(!r.at_end_of_piece());
    }

    #[test]
    fn a_list_grows_around_what_is_playing() {
        let mut r = Run::new(songs(50), 20, false).unwrap();
        r.give(20);
        r.grow(songs(400), true);
        assert_eq!((r.at, r.len(), r.stale, r.at_end_of_piece()), (20, 400, false, false));

        let mut r = Run::led([&songs(400)[300..302], &songs(50)].concat(), 2).unwrap();
        r.give(0);
        assert_eq!((r.get(0).unwrap().uri.as_str(), r.next().unwrap().uri.as_str(), r.len()), ("u300", "u301", 52));
        r.grow(songs(400), true);
        assert_eq!((r.get(0).unwrap().uri.as_str(), r.next().unwrap().uri.as_str(), r.stale), ("u300", "u301", true));
        whole(&r, 400);

        // Spotify took only the one song, so nothing after it is settled.
        let mut r = Run::new(songs(50), 49, false).unwrap();
        r.give(49);
        r.alone();
        r.grow(songs(400), true);
        assert_eq!((r.at, r.next().unwrap().uri.as_str(), r.at_end_of_piece()), (49, "u50", true));
        r.reorder(true, true);
        assert!(r.at_end_of_piece());
    }
}
