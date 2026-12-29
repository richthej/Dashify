//! Plain data shared by the Spotify client, the demo and the UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub name: String,
    pub id: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub uri: String,
    pub name: String,
    pub artists: Vec<Link>,
    pub album: Link,
    /// Small cover for lists, large for now-playing and visualizers.
    pub thumb: String,
    pub cover: String,
    pub ms: u32,
    pub explicit: bool,
    pub local: bool,
}
impl Track {
    pub fn by(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Album,
    Playlist,
    Artist,
}
/// Anything shown as a cover with two lines of text.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub kind: Kind,
    pub id: String,
    pub uri: String,
    pub name: String,
    pub sub: String,
    pub cover: String,
    pub total: u32,
    /// For playlists: whether Spotify lets this app list the tracks.
    pub mine: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Offset or cursor of the next page.
    pub next: Option<String>,
    pub total: u32,
}
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub tracks: Vec<Track>,
    pub albums: Vec<Card>,
    pub artists: Vec<Card>,
    pub playlists: Vec<Card>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub active: bool,
    pub volume: Option<u8>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Context,
    Track,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub image: String,
}

/// A change reported by whichever player is in charge.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    Track(Track),
    Playing(bool),
    /// Position, and how many milliseconds ago it was true.
    At { ms: u64, age: u64 },
    Volume(u8),
    Shuffle(bool),
    Repeat(Repeat),
    /// What Spotify plays next, and how many of those somebody added to its queue.
    Queue(Vec<Track>, usize),
    Quality(String),
    Context(String),
    Device { name: String, active: bool, ready: bool },
    /// Soloist turned a command down, in its own words.
    Refused(String),
}

/// What a block on the home page shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Quick,
    Picks,
    Recent,
    Repeat,
    TopArtists,
    Liked,
    Playlists,
    Albums,
    Visuals,
    /// One playlist, album or artist the listener put there.
    Pin(Kind, String),
}
impl What {
    pub const ALL: [What; 9] = [What::Quick, What::Picks, What::Recent, What::Repeat, What::TopArtists, What::Liked, What::Playlists, What::Albums, What::Visuals];
    pub fn key(&self) -> String {
        match self {
            What::Quick => "quick".into(),
            What::Picks => "picks".into(),
            What::Recent => "recent".into(),
            What::Repeat => "repeat".into(),
            What::TopArtists => "artists".into(),
            What::Liked => "liked".into(),
            What::Playlists => "playlists".into(),
            What::Albums => "albums".into(),
            What::Visuals => "visuals".into(),
            What::Pin(k, id) => format!("pin:{}:{id}", match k { Kind::Album => "album", Kind::Playlist => "playlist", Kind::Artist => "artist" }),
        }
    }
    pub fn parse(s: &str) -> Option<What> {
        if let Some((k, id)) = s.strip_prefix("pin:").and_then(|p| p.split_once(':')) {
            let k = match k { "album" => Kind::Album, "playlist" => Kind::Playlist, "artist" => Kind::Artist, _ => return None };
            return (!id.is_empty()).then(|| What::Pin(k, id.into()));
        }
        What::ALL.into_iter().find(|w| w.key() == s)
    }
    /// The visualizer picker has nothing more to show when taller.
    pub fn sizes(&self) -> &'static [Size] {
        if *self == What::Visuals { &[Size::Half, Size::Wide] } else { &[Size::Half, Size::Wide, Size::Tall] }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Half,
    Wide,
    Tall,
}
impl Size {
    pub fn name(self) -> &'static str {
        match self { Size::Half => "Half", Size::Wide => "Wide", Size::Tall => "Tall" }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub what: What,
    pub size: Size,
}
pub fn default_home() -> Vec<Module> {
    [(What::Quick, Size::Wide), (What::Picks, Size::Wide), (What::Recent, Size::Wide), (What::Repeat, Size::Half), (What::TopArtists, Size::Half)]
        .map(|(what, size)| Module { what, size }).to_vec()
}

/// Lower case without accents, so "Beyonce" finds "Beyoncé".
pub fn fold(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !('\u{300}'..='\u{36F}').contains(c)).map(|c| match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a', 'ç' | 'ć' | 'č' => 'c', 'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e', 'ì'..='ï' | 'ī' | 'ı' => 'i', 'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o', 'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u', 'ý' | 'ÿ' => 'y', 'š' | 'ś' | 'ş' => 's', 'ž' | 'ź' | 'ż' => 'z', 'ł' => 'l', 'ğ' => 'g', c => c,
    }).collect()
}
/// Which names contain every word typed, in any order: names starting that way first, then
/// those where each word starts a word, then the rest. Otherwise the given order stays.
pub fn matching<'a>(names: impl Iterator<Item = &'a str>, typed: &str) -> Vec<usize> {
    let typed = fold(typed.trim());
    let words: Vec<&str> = typed.split_whitespace().collect();
    let solid = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let mut hits: Vec<(u8, usize)> = names.enumerate().filter_map(|(i, name)| {
        let name = fold(name);
        let joined = solid(&name); // so "lofi" finds "Lo-Fi"
        let has = |w: &str| name.contains(w) || { let w = solid(w); !w.is_empty() && joined.contains(&w) };
        if !words.iter().all(|w| has(w)) { return None }
        let starts = |w: &str| name.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(w));
        Some((if name.starts_with(&typed) { 0 } else if words.iter().all(|w| starts(w)) { 1 } else { 2 }, i))
    }).collect();
    hits.sort();
    hits.into_iter().map(|h| h.1).collect()
}
