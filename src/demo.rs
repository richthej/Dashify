//! Demo mode's library. Every name is invented and every cover is painted by the code below.
use crate::claude::{self, Book, Day, Pick, Taste, Verdict};
use crate::model::*;

const ARTISTS: [&str; 8] = ["Glass Orchard", "Low Tide Radio", "Vesper Lines", "Marrow & Salt", "Northern Static", "Hollow Comet", "Paper Lantern Club", "Ines Okonedo-Vale"];
const ALBUMS: [(&str, usize, &str); 12] = [
    ("Refraction Season", 0, "2026"), ("Slow Water", 1, "2025"), ("The Blue Hour, Twice", 2, "2024"), ("Salt Cathedral", 3, "2026"),
    ("Signal Garden", 4, "2023"), ("Perihelion Letters", 5, "2025"), ("Everyone Left the Pool", 6, "2026"), ("Apricot Machine", 7, "2024"),
    ("Undertow Etiquette", 1, "2022"), ("Night Greenhouse", 0, "2024"), ("Copper Weather", 3, "2021"), ("Small Hours, Large Rooms", 5, "2023"),
];
const SONGS: [&str; 48] = [
    "Prism in the Kitchen", "Lens Flare Lullaby", "Condensation", "Half a Rainbow", "Harbour Lights Off", "Shallow End", "Moonpool", "Ferry to Nowhere",
    "Dusk Protocol", "Second Sunset", "Indigo Commute", "Streetlamp Choir", "Brine", "Votive", "White Mineral", "Nave",
    "Fern Frequency", "Antenna Bloom", "Static Rain", "Carrier Wave", "Dear Aphelion", "Tail of Ice", "Orbit Notes", "Long Ellipse",
    "Cannonball", "Lifeguard's Dream", "Chlorine Hearts", "Deep End Dancing", "Fuzz and Stone", "Orchard Engine", "Sugar Piston", "Pit",
    "Polite Current", "Drift Clause", "Seedling Disco", "Glasshouse 4 A.M.", "Verdigris", "Thunder Pennies", "Empty Ballroom", "Hallway Light",
    "Paper Boats", "Undertone", "Slow Shutter", "Amber Room", "Night Swim", "Tinfoil Stars", "Copperplate", "Last Bus Home",
];
const LISTS: [(&str, u32); 7] = [("Slow mornings", 14), ("Deep focus, no words", 22), ("Night drive", 18), ("Rain on the skylight", 12), ("Kitchen dancing", 20), ("Sunday reset", 16), ("Loud enough", 15)];

fn link(i: usize) -> Link {
    Link { name: ARTISTS[i].into(), id: format!("a{i}") }
}
/// Genres for the invented artists, in `genre::NAMES` bits.
pub fn genres(artist: &str) -> u32 {
    const OF: [&[&str]; 8] = [&["Indie", "Rock"], &["Electronic", "Ambient"], &["R&B", "Pop"], &["Folk", "Country"], &["Alternative", "Rock"], &["Ambient", "Classical"], &["Funk & disco", "House", "Pop"], &["Jazz", "R&B"]];
    let i = artist.trim_start_matches('a').parse::<usize>().unwrap_or(99);
    OF.get(i).map_or(0, |g| crate::genre::NAMES.iter().enumerate().filter(|(_, n)| g.contains(n)).map(|(b, _)| 1 << b).sum())
}
pub fn cover(i: usize) -> String {
    format!("demo:{i}")
}
pub fn track(n: usize) -> Track {
    let n = n % 48;
    let al = n / 4;
    let (name, by, _) = ALBUMS[al];
    Track {
        uri: format!("demo:track:{n}"), name: SONGS[n * 7 % 48].into(), artists: vec![link(by)], album: Link { name: name.into(), id: format!("al{al}") },
        thumb: cover(al), cover: cover(al), ms: 148_000 + ((n * 7919) % 110) as u32 * 1000, explicit: false, local: false,
    }
}
pub fn album(i: usize) -> Card {
    let (name, by, y) = ALBUMS[i];
    Card { kind: Kind::Album, id: format!("al{i}"), uri: format!("demo:album:{i}"), name: name.into(), sub: format!("{}  ·  {y}", ARTISTS[by]), cover: cover(i), total: 4, mine: true }
}
pub fn artist(i: usize) -> Card {
    Card { kind: Kind::Artist, id: format!("a{i}"), uri: format!("demo:artist:{i}"), name: ARTISTS[i].into(), sub: "Artist".into(), cover: cover(20 + i), total: 0, mine: true }
}
pub fn playlist(i: usize) -> Card {
    Card { kind: Kind::Playlist, id: format!("p{i}"), uri: format!("demo:playlist:{i}"), name: LISTS[i].0.into(), sub: "Playlist".into(), cover: cover(12 + i), total: LISTS[i].1, mine: true }
}
pub fn albums() -> Vec<Card> { (0..12).map(album).collect() }
pub fn artists() -> Vec<Card> { (0..8).map(artist).collect() }
pub fn playlists() -> Vec<Card> { (0..7).map(playlist).collect() }
pub fn liked() -> Vec<Track> { (0..34).map(|i| track(i * 11 + 3)).collect() }
pub fn detail(kind: Kind, id: &str) -> Option<(Card, Vec<Track>, Vec<Card>)> {
    let n: usize = id.trim_start_matches(|c: char| c.is_ascii_alphabetic()).parse().ok()?;
    Some(match kind {
        Kind::Album => (album(n.min(11)), (0..4).map(|t| track(n * 4 + t)).collect(), vec![]),
        Kind::Playlist => (playlist(n.min(6)), (0..LISTS[n.min(6)].1 as usize).map(|t| track(t * 13 + n * 5)).collect(), vec![]),
        Kind::Artist => (artist(n.min(7)), (0..48).map(track).filter(|t| t.artists[0].id == id).collect(), (0..12).filter(|a| ALBUMS[*a].1 == n).map(album).collect()),
    })
}
/// A sample of what Claude writes, about songs that don't exist.
pub fn book() -> Book {
    const TODAY: [(usize, &str); 7] = [
        (17, "The drums arrive half a bar late and stay there, the same drag you like in Vesper Lines' slower songs."),
        (29, "Only a harmonium and one close microphone. Listen for the breath before each chorus."),
        (22, "Tape hiss is used like a hi-hat. It keeps the pulse you asked for without anything you'd call a beat."),
        (41, "A brass band recorded from the next room, so every melody reaches you a little blurred."),
        (36, "The bass line walks down while the voice climbs, and neither hurries. Good for the walk home you described."),
        (26, "Three minutes of swimming-pool reverb around a very dry joke of a lyric."),
        (34, "The longest one today. The last ninety seconds are only the room emptying."),
    ];
    let day = |date: String, idea: &str, note: &str, list: &[(usize, &str)], loved: usize| Day {
        date, idea: idea.into(), note: note.into(), model: "Sample".into(), cost: 0.0,
        picks: list.iter().enumerate().map(|(i, (n, why))| {
            let t = track(*n);
            Pick { title: t.name.clone(), artist: t.by(), year: 2021 + (i as u32 * 5 + 1) % 6, why: (*why).into(), verdict: if i < loved { Verdict::Loved } else { Verdict::None }, track: Some(t), looked: true, ..Default::default() }
        }).collect(),
    };
    let bare = |n: &[usize]| n.iter().map(|n| (*n, "")).collect::<Vec<_>>();
    Book {
        taste: Taste {
            love: ["Vesper Lines", "slow drums", "songs that sound like a room"].map(Into::into).to_vec(), avoid: vec!["big festival drops".into()],
            about: "Mostly for walking home at night. I like it when a song takes its time.".into(), reach: 1,
        },
        days: vec![
            day(claude::today(), "Rooms you can hear", "Seven songs where the space around the music is half the instrument, from a dry closet to an empty ballroom.", &TODAY, 0),
            day("2026-12-27".into(), "Songs that arrive late", "Everything here waits a little longer than it should.", &bare(&[13, 21, 37, 25, 30, 18]), 2),
            day("2026-12-26".into(), "One voice, no choir", "Single voices, close up.", &bare(&[45, 5, 42, 39, 27]), 1),
        ],
        tries: Default::default(),
    }
}
pub fn search(q: &str) -> Found {
    let q = q.to_lowercase();
    let m = |s: &str| s.to_lowercase().contains(&q);
    Found {
        tracks: (0..48).map(track).filter(|t| m(&t.name) || m(&t.by()) || m(&t.album.name)).take(10).collect(),
        albums: albums().into_iter().filter(|c| m(&c.name) || m(&c.sub)).collect(),
        artists: artists().into_iter().filter(|c| m(&c.name)).collect(),
        playlists: playlists().into_iter().filter(|c| m(&c.name)).collect(),
    }
}

/// Paints cover `i` at `size` pixels: one of six abstract compositions in one of ten palettes.
pub fn paint(i: usize, size: u32) -> Vec<u8> {
    const P: [[u32; 5]; 10] = [
        [0x0B1D3A, 0x1F6FB2, 0x6FD3E8, 0xF7E3B0, 0xF08A5D], [0x07241F, 0x0F6B5C, 0x4FC3A1, 0xE9F5DB, 0xF2C14E], [0x1B1035, 0x5B2A86, 0xC2519C, 0xFFB199, 0xFFE8C7],
        [0x2B0F14, 0x9E2B25, 0xE8743B, 0xF9C784, 0xFFF3DC], [0x0A1A12, 0x2F5D3A, 0x8DB580, 0xDDD8A5, 0xC75D3A], [0x0C0F2C, 0x2F3EAA, 0x7F8CFF, 0xF1C6E7, 0xFF7B9C],
        [0x03293B, 0x028090, 0x00BFB2, 0xF0F3BD, 0xFF6F59], [0x3A1407, 0xC1440E, 0xF39237, 0xFFD9A0, 0x3D7A8C], [0x101418, 0x44566C, 0x94A9BE, 0xE7ECEF, 0xD1495B], [0x1E0A3C, 0x3F37C9, 0x4CC9F0, 0xB8F2E6, 0xF72585],
    ];
    let c = |k: usize| { let v = P[(i * 7 + i / 10) % 10][k % 5]; [(v >> 16 & 255) as f32 / 255.0, (v >> 8 & 255) as f32 / 255.0, (v & 255) as f32 / 255.0] };
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| { let t = t.clamp(0.0, 1.0); [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t] };
    let r = |k: usize| { let x = ((i * 131 + k * 71 + 17) as f32 * 12.9898).sin() * 43758.547; x - x.floor() };
    let aa = 2.0 / size as f32;
    let step = |d: f32| (0.5 - d / aa).clamp(0.0, 1.0); // 1 inside, 0 outside
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = ((px as f32 + 0.5) / size as f32, (py as f32 + 0.5) / size as f32);
            let mut v = mix(c(0), c(1), y * 0.9 + 0.1 * x);
            match i % 6 {
                0 => { // sun behind layered hills
                    let d = ((x - 0.5 - 0.2 * (r(1) - 0.5)).powi(2) + (y - 0.42).powi(2)).sqrt();
                    v = mix(v, c(3), (-d * 4.0).exp() * 0.8);
                    v = mix(v, mix(c(4), c(3), (0.7 - y) * 2.0), step(d - 0.21));
                    for k in 0..4 {
                        let f = k as f32;
                        let h = 0.56 + f * 0.11 + 0.05 * ((x * (3.0 + f * 1.3) + r(k + 3) * 6.0) * 2.0).sin() + 0.02 * (x * 13.0 + f).sin();
                        v = mix(v, mix(mix(c(2), c(1), f / 3.0), c(0), f / 4.0), step(h - y));
                    }
                }
                1 => { // nested offset rings
                    for k in 0..7 {
                        let rr = 0.62 - k as f32 * 0.085;
                        let (cx, cy) = (0.5 + (r(1) - 0.5) * k as f32 * 0.07, 0.5 + (r(2) - 0.5) * k as f32 * 0.09);
                        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - rr;
                        v = mix(v, mix(v, c(k + 1), 0.86), step(d));
                        v = mix(v, [0.0; 3], (step(d) - step(d + 0.03)).max(0.0) * 0.10);
                    }
                }
                2 => { // folded ribbons
                    for k in 0..9 {
                        let f = k as f32 / 9.0;
                        let w = f + 0.10 * ((y * 5.0 + f * 7.0 + r(1) * 6.0).sin()) + 0.04 * (y * 11.0 + f * 3.0).sin();
                        let sh = ((x - w) * 9.0).clamp(0.0, 1.0);
                        if x > w { v = mix(mix(c(k), c(k + 1), sh), c(0), (1.0 - (x - w) * 22.0).clamp(0.0, 1.0) * 0.45); }
                    }
                }
                3 => { // quarter-circle tiles
                    let n = 4.0;
                    let (tx, ty) = ((x * n).floor(), (y * n).floor());
                    let (mut u, mut w) = (x * n - tx, y * n - ty);
                    let h = r((tx * 7.0 + ty * 13.0) as usize + 5);
                    if h > 0.5 { u = 1.0 - u; }
                    if (h * 4.0).fract() > 0.5 { w = 1.0 - w; }
                    let (a, b) = ((h * 5.0) as usize, (h * 17.0) as usize % 5);
                    v = mix(c(a), c(if a == b { b + 1 } else { b }), ((0.5 - ((u * u + w * w).sqrt() - 0.96) / (aa * n)).clamp(0.0, 1.0)) * 1.0);
                }
                4 => { // soft orbs
                    v = mix(c(0), c(1), y);
                    for k in 0..6 {
                        let d = ((x - r(k * 2 + 1)).powi(2) + (y - r(k * 2 + 2)).powi(2)).sqrt() / (0.22 + 0.25 * r(k + 30));
                        v = mix(v, c(k + 1), (1.0 - d).max(0.0).powf(0.8) * 0.9);
                    }
                }
                _ => { // horizon lines
                    let d = ((x - 0.5).powi(2) + (y - 0.46).powi(2)).sqrt();
                    v = mix(c(0), c(1), y);
                    let slit = ((y * 34.0).fract() - (0.25 + y * 0.6)).signum();
                    v = mix(v, mix(c(3), c(4), y * 1.4), step(d - 0.32) * if y > 0.44 && slit < 0.0 { 0.0 } else { 1.0 });
                }
            }
            let g = ((px * 7919 + py * 104_729 + px * py) % 251) as f32 / 251.0 - 0.5;
            for k in [2, 1, 0] { out.push(((v[k] + g * 0.018).clamp(0.0, 1.0) * 255.0) as u8); }
            out.push(255);
        }
    }
    out
}
