//! What kind of music an artist makes. Spotify doesn't tell apps, so a table made from Wikidata by
//! `tools/genres.py` ships with the app: looking a genre up never leaves this PC.
use crate::app::Feed;
use crate::model::Track;

/// In the order of the table's bits. `Other` stands for songs whose artists aren't in the table.
pub const NAMES: [&str; 32] = [
    "Pop", "Rock", "Hip-hop", "R&B", "Indie", "Alternative", "Electronic", "House", "Techno", "Drum & bass", "Metal", "Punk", "Jazz", "Blues", "Classical", "Folk",
    "Country", "Latin", "Reggae", "Afro", "K-pop", "J-pop", "C-pop", "South Asian", "Funk & disco", "Ambient", "Soundtracks", "Christian", "World", "Experimental", "Children's", "Other",
];
pub const OTHER: usize = 31;
/// Sorted pairs of little-endian u32: a hash of the artist's id, then one bit per genre.
static TABLE: &[u8] = include_bytes!("../assets/genres.bin");

fn word(at: usize) -> u32 {
    u32::from_le_bytes(TABLE[at * 4..at * 4 + 4].try_into().unwrap())
}
/// One bit per genre an artist is known for; 0 when unknown.
pub fn of(artist: &str) -> u32 {
    if artist.is_empty() { return 0 }
    let h = artist.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    let (mut a, mut z) = (0, TABLE.len() / 8);
    while a < z {
        let m = (a + z) / 2;
        if word(m * 2) < h { a = m + 1 } else { z = m }
    }
    if a < TABLE.len() / 8 && word(a * 2) == h { word(a * 2 + 1) } else { 0 }
}
/// A song is what its first artist with a known genre is.
pub fn song(t: &Track, look: fn(&str) -> u32) -> u32 {
    t.artists.iter().map(|a| look(&a.id)).find(|b| *b != 0).unwrap_or(1 << OTHER)
}

/// The genre chips over a list of songs: which exist, which one is on and what it leaves.
#[derive(Default)]
pub struct Chips {
    pub on: Option<usize>,
    /// Showing every chip instead of one line of them.
    pub all: bool,
    /// Genres that occur, most common first.
    pub order: Vec<usize>,
    /// The songs of the genre that is on.
    pub shown: Feed<Track>,
    made_for: Option<(usize, String, String, Option<usize>)>,
}
impl Chips {
    /// Brings everything up to date with the list; cheap when nothing changed.
    pub fn refresh(&mut self, f: &Feed<Track>, look: fn(&str) -> u32) {
        let end = |t: Option<&Track>| t.map(|t| t.uri.clone()).unwrap_or_default();
        let key = Some((f.items.len(), end(f.items.first()), end(f.items.last()), self.on));
        if self.made_for == key { return }
        let bits: Vec<u32> = f.items.iter().map(|t| song(t, look)).collect();
        let count = |g: usize| bits.iter().filter(|b| *b >> g & 1 == 1).count();
        let mut found: Vec<(usize, usize)> = (0..NAMES.len()).map(|g| (count(g), g)).filter(|c| c.0 > 0 || Some(c.1) == self.on).collect();
        found.sort_by_key(|c| (c.1 == OTHER, usize::MAX - c.0));
        // While one is on, the others hold their places: more songs arriving mustn't move a chip from under the pointer.
        let held: Vec<usize> = if self.on.is_some() { self.order.iter().copied().filter(|g| found.iter().any(|c| c.1 == *g)).collect() } else { vec![] };
        let fresh: Vec<usize> = found.iter().map(|c| c.1).filter(|g| !held.contains(g)).collect();
        self.order = held.into_iter().chain(fresh).collect();
        if self.order == [OTHER] && self.on.is_none() { self.order.clear() }
        let left = self.on.map(|g| f.items.iter().zip(&bits).filter(|(_, b)| *b >> g & 1 == 1).map(|(t, _)| t.clone()).collect());
        self.shown = Feed::full(left.unwrap_or_default());
        self.made_for = key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Link;

    #[test]
    fn the_table_knows_well_known_artists() {
        assert!(TABLE.len() % 8 == 0 && TABLE.len() / 8 > 40_000);
        assert!((1..TABLE.len() / 8).all(|i| word(i * 2 - 2) < word(i * 2)), "sorted, no repeats");
        let has = |id: &str, g: &str| of(id) >> NAMES.iter().position(|n| *n == g).unwrap() & 1 == 1;
        for (id, yes, no) in [
            ("4Z8W4fKeB5YxbusRsdQVPb", "Alternative", "Country"), // Radiohead
            ("2YZyLoL8N0Wb9xBt1NhZWg", "Hip-hop", "Metal"),       // Kendrick Lamar
            ("0kbYTNQb4Pb1rPbbaF0pT4", "Jazz", "Pop"),            // Miles Davis
            ("2ye2Wgw4gimLv2eAKyk1NB", "Metal", "Pop"),           // Metallica
            ("5aIqB5nVVvmFsvSdExz408", "Classical", "Rock"),      // J. S. Bach
            ("3Nrfpe0tUJi4K4DXYWgMUX", "K-pop", "J-pop"),         // BTS
            ("2RQXRUsr4IW1f3mKyKsy4B", "Folk", "K-pop"),          // Noah Kahan
            ("4q3ewBCX7sLwd24euuV69X", "Latin", "Rock"),          // Bad Bunny
        ] {
            assert!(has(id, yes) && !has(id, no), "{id}: {:?}", (0..32).filter(|g| of(id) >> g & 1 == 1).map(|g| NAMES[g]).collect::<Vec<_>>());
        }
        assert_eq!((of(""), of("0000000000000000000000")), (0, 0));
    }

    #[test]
    fn chips_follow_the_list() {
        fn look(id: &str) -> u32 { match id { "rock" => 0b10, "pop" => 0b1, "both" => 0b11, _ => 0 } }
        let t = |i: usize, by: &[&str]| Track { uri: format!("t{i}"), artists: by.iter().map(|a| Link { name: a.to_string(), id: a.to_string() }).collect(), ..Default::default() };
        let mut f = Feed::full(vec![t(0, &["rock"]), t(1, &["new", "pop"]), t(2, &["both", "pop"]), t(3, &["new"]), t(4, &["rock"])]);
        let mut c = Chips::default();
        c.refresh(&f, look);
        assert_eq!(c.order, [1, 0, OTHER], "most songs first, the unknown last");
        c.on = Some(0);
        c.refresh(&f, look);
        assert_eq!(c.shown.items.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), ["t1", "t2"]);
        for i in 5..9 { f.items.push(t(i, &["pop"])) }
        c.refresh(&f, look);
        assert_eq!((c.shown.items.len(), &c.order[..]), (6, &[1, 0, OTHER][..]), "new songs join, chips stay where they are");
        c.on = None;
        c.refresh(&f, look);
        assert_eq!(c.order, [0, 1, OTHER]);
        c.refresh(&Feed::full(vec![t(0, &["new"])]), look);
        assert!(c.order.is_empty(), "nothing to choose between");
    }
}
