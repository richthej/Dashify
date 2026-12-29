//! Every screen. Pages draw on the layer beneath the glass; chrome draws on top of it.
use super::*;
use crate::app::{Account, Act, App, Feed, Menu, Pop, Sheet, Solo, View, addable};
use crate::claude::{self, Verdict};
use crate::genre::{self, Chips};
use crate::gfx::{VIZ_BLURB, VIZ_NAMES};
use crate::model::*;
use crate::spotify::{api::enc, auth, soloist};

/// Text being edited and other view-only state.
#[derive(Default)]
pub struct Local {
    pub query: String,
    /// What the sidebar's playlists are narrowed to.
    pub find: String,
    /// What the playlists in the "Add to playlist" list are narrowed to, and the song it was opened for.
    pub add: String,
    adding: Option<String>,
    /// Genres over the liked songs.
    pub chips: Chips,
    pub client_id: String,
    pub steps: bool,
    /// Seconds since the pointer last moved.
    pub idle: f32,
    /// 0 browsing .. 1 immersive, eased.
    pub deep: f32,
    pub bands: [f32; 4],
    pub accent: Color3,
    /// Rearranging the home page.
    pub edit: bool,
    drag: Option<Drag>,
    key: String,
    solo_key: String,
    love: String,
    avoid: String,
    about: String,
    writing: bool,
}
/// A home block in the hand, and where it was grabbed.
struct Drag {
    what: What,
    grab: (f32, f32),
}
pub type Color3 = Option<Color>;
impl Local {
    fn hue(&self) -> Color {
        self.accent.unwrap_or(crate::palette::Palette::default().accent)
    }
}

const SIDE: f32 = 236.0;
const GAP: f32 = 14.0;
const TOP: f32 = 84.0;
const BAR: f32 = 78.0;
const GREEN: Color = Color(0.62, 0.93, 0.76, 1.0);
const AMBER: Color = Color(1.0, 0.82, 0.55, 1.0);

type Out = Vec<Act>;

pub fn draw(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    if app.view != View::Home || app.immersive { (l.edit, l.drag) = (false, None) }
    l.deep = ui.anim(id("deep", 0), app.immersive as u32 as f32, 9.0, 1.0);
    if app.view == View::Welcome {
        welcome(ui, app, l, out);
    } else {
        let a = 1.0 - l.deep;
        if a > 0.01 {
            ui.layer = Layer::Page;
            ui.alpha = a;
            page(ui, app, l, out);
            ui.layer = Layer::Chrome;
            ui.alpha = 1.0;
            sidebar(ui, app, l, out);
            search(ui, app, l, out);
        }
        // In immersive mode the visualizer picker leaves when the pointer rests. The player bar stays.
        let rest = app.immersive && l.idle > 2.8 && app.playing && app.pop.is_none();
        let shown = ui.anim(id("shown", 0), if rest { 0.0 } else { 1.0 }, 6.0, 1.0);
        if l.deep > 0.01 {
            ui.layer = Layer::Chrome;
            poster(ui, app, l, shown, out);
        }
        ui.layer = Layer::Chrome;
        transport(ui, app, l, out);
        popover(ui, app, l, out);
    }
    ui.layer = Layer::Chrome;
    ui.over = true;
    controls(ui, app, l);
    ui.over = false;
    toast(ui, app, l, out);
    ui.draw_tooltip();
}

// ---- chrome ----

fn controls(ui: &mut Ui, app: &App, l: &Local) {
    let full = crate::win::is_full();
    let rest = app.immersive && l.idle > 2.8 && app.playing;
    let a = ui.anim(id("wc", 0), if rest { 0.0 } else { 1.0 }, 6.0, 1.0);
    if a < 0.02 {
        return;
    }
    ui.alpha = a;
    let r = rect(ui.w - 14.0 - 126.0, 14.0, 126.0, 36.0);
    ui.pane(Pane { bevel: 12.0, depth: 16.0, shadow: 0.2, ..Default::default() }.add(r, 18.0));
    let b = |i: f32| rect(r.x + 5.0 + i * 39.0, r.y, 38.0, 36.0);
    if ui.icon_button("min", '\u{E921}', b(0.0), 10.0, INK, "").clicked { crate::win::minimize() }
    let glyph = if crate::win::zoomed() || full { '\u{E923}' } else { '\u{E922}' };
    if ui.icon_button("max", glyph, b(1.0), 10.0, INK, "").clicked {
        if full { crate::win::fullscreen(false) } else { crate::win::toggle_max() }
    }
    if ui.icon_button("close", '\u{E8BB}', b(2.0), 10.0, INK, "").clicked { crate::win::close() }
    ui.alpha = 1.0;
}
pub fn max_button(w: f32) -> Rect {
    rect(w - 14.0 - 126.0 + 44.0, 14.0, 38.0, 36.0)
}

fn sidebar(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    let x = GAP - l.deep * (SIDE + 40.0);
    let r = rect(x, GAP, SIDE, ui.h - 2.0 * GAP);
    let row = |i: usize| rect(r.x + 10.0, r.y + 60.0 + i as f32 * 40.0, r.w - 20.0, 38.0);
    let nav = [(View::Home, '\u{E80F}', "Home"), (View::Liked, '\u{EB51}', "Liked Songs"), (View::Albums, '\u{E93C}', "Albums"), (View::Artists, '\u{E77B}', "Artists"), (View::Picks, '\u{E734}', "Daily picks")];

    let find = rect(r.x + 10.0, row(nav.len()).y + 6.0, r.w - 20.0, 36.0);
    let top = find.bottom() + 8.0;
    let list = rect(r.x, top, r.w, r.bottom() - top - 66.0);
    let feed = &app.playlists;
    let finding = !l.find.trim().is_empty();
    let shown: Vec<usize> = if finding { matching(feed.items.iter().map(|c| c.name.as_str()), &l.find) } else { (0..feed.items.len()).collect() };
    let n = shown.len();
    // Results scroll on their own, so clearing the search returns to where the list was.
    let scroll = if finding { "found" } else { "lists" };
    let off = ui.scroller(scroll, list, n as f32 * 48.0 + 8.0);

    // One selection droplet travels between every entry, including playlists.
    let mut pane = Pane { bevel: 20.0, depth: 30.0, frost: 0.72, ..Default::default() }.add(r, 26.0);
    let sel = nav.iter().position(|v| v.0 == app.view).map(row).or_else(|| {
        let i = shown.iter().position(|i| app.view == View::Detail(Kind::Playlist, feed.items[*i].id.clone()))?;
        Some(rect(r.x + 10.0, list.y + i as f32 * 48.0 - off, r.w - 20.0, 46.0))
    }).filter(|s| s.y > row(0).y - 4.0 && s.bottom() < list.bottom() + 6.0);
    let vis = ui.anim(id("selvis", 0), sel.is_some() as u32 as f32, 20.0, 1.0);
    let at = sel.unwrap_or(ui.last_sel);
    ui.last_sel = at;
    if vis > 0.02 {
        let d = ui.droplet(id("sel", 0), at);
        pane = pane.lens(d, d.h.min(38.0) / 2.0, vis);
    }
    ui.pane(pane);
    ui.hit(id("side", 0), r);

    logo(ui, rect(r.x + 18.0, r.y + 16.0, 28.0, 28.0));
    ui.text("Dashify", rect(r.x + 54.0, r.y + 14.0, 150.0, 32.0), font(17, 650), INK);
    for (i, (v, icon, name)) in nav.iter().cloned().enumerate() {
        let b = row(i);
        let h = ui.button(id("nav", i), b);
        let on = app.view == v;
        let a = ui.anim(id("nav", i) ^ 1, (h.hover && !on) as u32 as f32, 24.0, 1.0);
        ui.fill(b, 19.0, WHITE.a(0.07 * a));
        let c = if on { WHITE } else { INK2.mix(INK, a) };
        ui.icon(icon, rect(b.x + 10.0, b.y, 22.0, b.h), 15.0, c);
        ui.text(name, rect(b.x + 44.0, b.y, b.w - 50.0, b.h), if on { STRONG } else { BODY }, c);
        if h.clicked { out.push(Act::Go(v)) }
    }
    // The heading of the list is also its search box.
    let fk = id("find", 0);
    let on = ui.anim(fk ^ 5, (ui.focus == fk) as u32 as f32, 24.0, 1.0);
    if ui.hit(id("findpill", 0), find).clicked { ui.focus = fk }
    ui.fill(find, 18.0, Color(0.0, 0.0, 0.0, 0.16 + 0.10 * on));
    ui.stroke(find.inset(0.5), 17.5, WHITE.a(0.09 + 0.24 * on), 1.0);
    ui.icon('\u{E721}', rect(find.x + 10.0, find.y, 22.0, find.h), 13.0, INK2);
    let before = l.find.clone();
    let left = ui.focus == fk && ui.input.keys.iter().any(|k| k.0 == Key::Escape);
    let enter = ui.field("find", rect(find.x + 44.0, find.y + 2.0, find.w - if before.is_empty() { 56.0 } else { 80.0 }, find.h - 4.0), &mut l.find, "Search playlists");
    let clear = !before.is_empty() && ui.icon_button("findclear", '\u{E711}', rect(find.right() - 34.0, find.y + 3.0, 30.0, 30.0), 10.0, INK2, "Clear").clicked;
    if left || clear { l.find.clear() }
    if l.find != before { ui.scroll.insert(id("found", 0), (0.0, 0.0)); }
    if enter && finding && let Some(i) = shown.first() { out.push(Act::Go(View::Detail(Kind::Playlist, feed.items[*i].id.clone()))) }

    ui.push(list);
    let (a, z) = ((off / 48.0) as usize, ((off + list.h) / 48.0) as usize + 1);
    for i in a..z.min(n) {
        let c = &feed.items[shown[i]];
        let b = rect(r.x + 10.0, list.y + i as f32 * 48.0 - off, r.w - 20.0, 46.0);
        let k = id("pl", i);
        let h = ui.button(k, b);
        let on = app.view == View::Detail(Kind::Playlist, c.id.clone());
        let v = ui.anim(k ^ 1, (h.hover && !on) as u32 as f32, 24.0, 1.0);
        ui.fill(b, 19.0, WHITE.a(0.07 * v));
        ui.image(&c.cover, 96, rect(b.x + 6.0, b.y + 5.0, 36.0, 36.0), 10.0);
        let live = !app.context.is_empty() && app.context == c.uri;
        let ink = if live { l.hue() } else if on { WHITE } else { INK2.mix(INK, v) };
        ui.text(&c.name, rect(b.x + 52.0, b.y, b.w - if live { 86.0 } else { 62.0 }, b.h), if on { STRONG } else { BODY }, ink);
        if live { bars(ui, rect(b.right() - 26.0, b.cy() - 7.0, 14.0, 14.0), l, app.playing) }
        if h.clicked { out.push(Act::Go(View::Detail(Kind::Playlist, c.id.clone()))) }
        if h.double { out.push(Act::PlayCard(c.clone())) }
    }
    ui.unclip();
    // A search covers every playlist, so it fetches the ones a long list hasn't loaded yet.
    let rest = feed.next.is_some() && feed.error.is_none();
    if rest && !feed.busy && (finding || z + 12 >= n) { out.push(Act::MorePlaylists) }
    if n == 0 {
        let (s, retry) = if rest { ("Loading…".into(), false) } else { feed_note(feed, if finding { "No playlist has that name." } else { "No playlists yet" }) };
        ui.text(&s, rect(r.x + 22.0, list.y, r.w - 40.0, 30.0), SMALL, INK3);
        if retry && link(ui, "plretry", "Try again", r.x + 22.0, list.y + 28.0, l.hue()) { out.push(Act::Retry(app.view.clone())) }
        if finding && !rest && !retry && feed.loaded && link(ui, "findwide", "Search everywhere", r.x + 22.0, list.y + 28.0, l.hue()) {
            l.query = l.find.trim().to_string();
            out.push(Act::Query(l.query.clone()));
        }
    }
    ui.scrollbar(scroll, list, n as f32 * 48.0 + 8.0);

    // Account and settings
    let y = r.bottom() - 58.0;
    ui.fill(rect(r.x + 18.0, y - 1.0, r.w - 36.0, 1.0), 0.0, WHITE.a(0.10));
    let b = rect(r.x + 10.0, y + 8.0, r.w - 20.0, 42.0);
    let h = ui.button(id("acct", 0), b);
    let on = app.view == View::Settings;
    let v = ui.anim(id("acct", 1), if on { 1.6 } else { h.hover as u32 as f32 }, 24.0, 1.0);
    ui.fill(b, 21.0, WHITE.a(0.08 * v));
    let (name, img) = match &app.account { Account::In(p) if !p.name.is_empty() => (p.name.as_str(), p.image.as_str()), Account::Demo => ("Demo mode", ""), _ => ("Account", "") };
    let av = rect(b.x + 6.0, b.y + 6.0, 30.0, 30.0);
    if img.is_empty() {
        ui.fill(av, 15.0, l.hue().a(0.85));
        ui.text_in(&name.chars().next().unwrap_or('D').to_uppercase().to_string(), av, STRONG, Color(0.05, 0.06, 0.08, 1.0), Align::Center);
    } else { ui.image(img, 96, av, 15.0) }
    ui.text(name, rect(b.x + 46.0, b.y, b.w - 84.0, b.h), BODY, INK);
    ui.icon('\u{E713}', rect(b.right() - 36.0, b.y, 28.0, b.h), 14.0, INK2);
    if h.clicked { out.push(Act::Go(View::Settings)) }
}

/// The mark: a droplet with a lit rim.
fn logo(ui: &mut Ui, r: Rect) {
    ui.fade(r, r.w / 2.0, Color(0.80, 0.95, 1.0, 0.95), Color(0.36, 0.56, 0.98, 0.75), false);
    ui.fade(rect(r.x + r.w * 0.16, r.y + r.h * 0.10, r.w * 0.68, r.h * 0.42), r.w * 0.21, WHITE.a(0.85), WHITE.a(0.0), false);
    ui.stroke(r.inset(0.6), r.w / 2.0 - 0.6, WHITE.a(0.75), 1.2);
    let c = Color(0.04, 0.10, 0.24, 0.85);
    for (i, h) in [0.26, 0.46, 0.32].into_iter().enumerate() {
        let w = r.w * 0.095;
        ui.fill(rect(r.x + r.w * (0.32 + 0.18 * i as f32) - w / 2.0, r.cy() + r.h * 0.06 - r.h * h / 2.0, w, r.h * h), w / 2.0, c);
    }
}

fn content_x(ui: &Ui) -> (f32, f32) {
    let x = GAP + SIDE + GAP;
    (x, ui.w - x - GAP)
}

fn search(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    let (cx, cw) = content_x(ui);
    let y = GAP - l.deep * 90.0;
    let back = !app.history.is_empty();
    // The back button is a bead that pinches off the search pill.
    let t = ui.anim(id("backdrop", 0), back as u32 as f32, 14.0, 0.72);
    let (bx, sx) = (cx + 22.0, cx + 54.0 * t);
    let w = (cw - 170.0 - 54.0).clamp(220.0, 440.0);
    let pill = rect(sx, y, w, 44.0);
    let bead = rect(bx - 22.0 * lerp(0.6, 1.0, t.min(1.0)), y + 22.0 - 22.0 * lerp(0.6, 1.0, t.min(1.0)), 44.0 * lerp(0.6, 1.0, t.min(1.0)), 44.0 * lerp(0.6, 1.0, t.min(1.0)));
    ui.pane(Pane { smooth: 16.0 * t.clamp(0.02, 1.0), bevel: 14.0, depth: 20.0, shadow: 0.24, ..Default::default() }.add(pill, 22.0).add(if t < 0.05 { pill } else { bead }, 22.0));
    ui.hit(id("searchpill", 0), pill);
    if t > 0.5 && ui.icon_button("back", '\u{E72B}', bead, 13.0, INK, "Back").clicked { out.push(Act::Back) }
    ui.icon('\u{E721}', rect(pill.x + 14.0, pill.y, 20.0, 44.0), 14.0, INK2);
    let has = !l.query.is_empty();
    let before = l.query.clone();
    let hint = if app.demo() { "Search the demo library" } else { "Search songs, albums, artists" };
    if ui.field("search", rect(pill.x + 44.0, pill.y + 4.0, pill.w - if has { 88.0 } else { 60.0 }, 36.0), &mut l.query, hint) { out.push(Act::Query(l.query.clone())) }
    if has && ui.icon_button("clear", '\u{E711}', rect(pill.right() - 40.0, pill.y + 5.0, 34.0, 34.0), 11.0, INK2, "Clear").clicked { l.query.clear() }
    if before != l.query { out.push(Act::Query(l.query.clone())) }
}

fn time(ms: u32) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn transport(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    let (cx, cw) = content_x(ui);
    let y = ui.h - GAP - BAR;
    // The bar slides to the middle of the window as the sidebar leaves.
    let w0 = cw.min(1080.0);
    let w1 = (ui.w - 2.0 * GAP).min(980.0);
    let w = lerp(w0, w1, l.deep);
    let b = rect(lerp(cx + (cw - w0) / 2.0, (ui.w - w1) / 2.0, l.deep), y, w, BAR);
    let have = app.now.is_some();
    let dim = if have { 1.0 } else { 0.45 };

    let right_w = if w > 900.0 { 262.0 } else { 146.0 };
    let mid_w = (w * 0.42).clamp(236.0, 430.0);
    let mid = rect(b.x + (w - mid_w) / 2.0 + if w > 900.0 { 0.0 } else { 6.0 }, b.y, mid_w, BAR);

    let play = rect(mid.cx() - 21.0, b.y + 8.0, 42.0, 42.0);
    let pk = id("play", 0);
    let ph = ui.button(pk, play);
    let swell = ui.anim(pk ^ 1, if ph.held { 0.90 } else if ph.hover { 1.07 } else { 1.0 }, 30.0, 0.5);
    let ms = app.now.as_ref().map(|t| t.ms).unwrap_or(0);
    let track = rect(mid.x + 42.0, b.y + 59.0, mid.w - 84.0, 4.0);
    let pos = app.position();
    ui.hit(id("bar", 0), b);
    // Re-register so the button wins over the bar's own hit area.
    ui.button(pk, play);
    let hue = l.hue();
    let (seek, _, thumb, grow) = ui.slider("seek", track, if ms > 0 { pos as f32 / ms as f32 } else { 0.0 }, hue.a(dim));
    if let Some(v) = seek && have && ui.input.released { out.push(Act::Seek((v * ms as f32) as u32)) }
    let mut pane = Pane { bevel: 22.0, depth: 34.0, frost: 0.66, ..Default::default() }.add(b, BAR / 2.0).lens(play.scaled(swell), 21.0 * swell, 1.0);
    let (bw, bh) = (lerp(6.0, 26.0, grow), lerp(6.0, 18.0, grow));
    if have { pane = pane.lens(rect(thumb.0 - bw / 2.0, thumb.1 - bh / 2.0, bw, bh), bh / 2.0, 0.25 + 0.75 * grow) }
    ui.pane(pane);
    if have && grow < 0.6 { ui.fill(rect(thumb.0 - 4.0, thumb.1 - 4.0, 8.0, 8.0), 4.0, WHITE.a(1.0 - grow / 0.6)) }

    let shown = seek.map(|v| (v * ms as f32) as u32).unwrap_or(pos);
    if have {
        ui.text_in(&time(shown), rect(mid.x - 14.0, track.y - 8.0, 46.0, 20.0), TINY, INK2, Align::Right);
        ui.text(&time(ms), rect(mid.right() - 32.0, track.y - 8.0, 46.0, 20.0), TINY, INK2);
    }
    ui.icon(if app.playing { '\u{F8AE}' } else { '\u{F5B0}' }, play.scaled(swell), 17.0 * swell, WHITE.a(dim));
    if ph.clicked && have { out.push(Act::Toggle) }
    let side = |d: f32| rect(play.cx() + d - 17.0, play.cy() - 17.0, 34.0, 34.0);
    if ui.icon_button("prev", '\u{F8AC}', side(-46.0), 14.0, INK.a(dim), "Previous").clicked && have { out.push(Act::Prev) }
    if ui.icon_button("next", '\u{F8AD}', side(46.0), 14.0, INK.a(dim), "Next").clicked && have { out.push(Act::Next) }
    let on = |f: bool| if f { hue } else { INK2.a(dim) };
    if ui.icon_button("shuffle", '\u{E8B1}', side(-90.0), 14.0, on(app.shuffle), if app.shuffle { "Shuffle is on" } else { "Shuffle" }).clicked { out.push(Act::Shuffle) }
    let (ri, rt) = match app.repeat { Repeat::Off => ('\u{E8EE}', "Repeat"), Repeat::Context => ('\u{E8EE}', "Repeating all"), Repeat::Track => ('\u{E8ED}', "Repeating this song") };
    if ui.icon_button("repeat", ri, side(90.0), 14.0, on(app.repeat != Repeat::Off), rt).clicked { out.push(Act::Repeat) }

    // Now playing
    let art = rect(b.x + 11.0, b.y + 11.0, 56.0, 56.0);
    if let Some(t) = &app.now {
        let h = ui.button(id("cover", 0), art);
        let z = ui.anim(id("cover", 1), if h.hover { 1.05 } else { 1.0 }, 26.0, 0.6);
        ui.image(if t.cover.is_empty() { &t.thumb } else { &t.cover }, 192, art.scaled(z), 28.0 * z);
        ui.stroke(art.scaled(z).inset(0.5), 27.5 * z, WHITE.a(0.25), 1.0);
        if h.hover {
            ui.fill(art.scaled(z), 28.0 * z, Color(0.0, 0.0, 0.0, 0.38));
            ui.icon(if app.immersive { '\u{E73F}' } else { '\u{E740}' }, art, 16.0, WHITE);
        }
        ui.tooltip(id("cover", 0), h.hover, if app.immersive { "Back to browsing" } else { "Fill the window with the visualizer" }, art);
        if h.clicked { out.push(Act::Immersive(!app.immersive)) }
        let tx = art.right() + 14.0;
        let room = play.cx() - 112.0 - tx;
        let heart = room > 120.0;
        let add = room > 165.0 && app.listable(t);
        let dots = room > 200.0;
        let tw = (room - if dots { 108.0 } else if add { 74.0 } else if heart { 40.0 } else { 0.0 }).max(20.0);
        title(ui, app, id("nowtitle", 0), t, rect(tx, b.y + 17.0, tw, 22.0), STRONG, INK, out);
        artists(ui, "now", t, tx, b.y + 38.0, tw, out);
        if heart {
            let used = ui.m.width(&t.name, STRONG).max(ui.m.width(&t.by(), SMALL)).min(tw);
            let s = app.saved.get(&t.uri).copied().unwrap_or(false);
            if ui.icon_button("heart", if s { '\u{EB52}' } else { '\u{EB51}' }, rect(tx + used + 8.0, b.cy() - 16.0, 32.0, 32.0), 14.0, if s { hue } else { INK2 }, if s { "Remove from Liked Songs" } else { "Save to Liked Songs" }).clicked {
                out.push(Act::Heart(t.uri.clone(), Some(t.clone())));
            }
            if add { plus(ui, app, "baradd", t, rect(tx + used + 42.0, b.cy() - 16.0, 32.0, 32.0), INK2, out) }
            if dots { more(ui, "barmore", t, rect(tx + used + if add { 76.0 } else { 42.0 }, b.cy() - 16.0, 32.0, 32.0), INK2, None, out) }
        }
        // In a small window there may be no room for the buttons, but the menu has the same.
        let m = ui.input.mouse;
        if ui.input.right && app.pop.is_none() && rect(b.x, b.y, play.cx() - 112.0 - b.x, b.h).has(m) { out.push(menu(t, m, None)) }
    } else {
        ui.fill(art, 28.0, WHITE.a(0.07));
        ui.icon('\u{EC4F}', art, 18.0, INK3);
        ui.text("Nothing playing", rect(art.right() + 14.0, b.y, 160.0, BAR), BODY, INK3);
    }

    // Tools
    let rx = b.right() - right_w - 14.0;
    let tool = |i: f32| rect(rx + i * 42.0, b.cy() - 19.0, 38.0, 38.0);
    let vk = tool(0.0);
    let h = ui.button(id("vizbtn", 0), vk);
    let a = ui.anim(id("vizbtn", 1), (h.hover || app.pop == Some(Pop::Viz)) as u32 as f32, 24.0, 1.0);
    ui.fill(vk, 19.0, WHITE.a(0.11 * a));
    ui.mark(app.cfg.viz, vk.inset(10.0), INK2.mix(WHITE, a));
    ui.tooltip(id("vizbtn", 0), h.hover && app.pop.is_none(), "Visualizer", vk);
    if h.clicked { out.push(Act::Open(Pop::Viz)) }
    if ui.icon_button("queue", '\u{E90B}', tool(1.0), 15.0, if app.pop == Some(Pop::Queue) { hue } else { INK2 }, "Queue").clicked { out.push(Act::Open(Pop::Queue)) }
    let other = app.signed_in() && app.solo != Solo::Ready;
    if ui.icon_button("devices", '\u{E7F6}', tool(2.0), 15.0, if app.pop == Some(Pop::Devices) || other && have { hue } else { INK2 }, "Devices").clicked { out.push(Act::Open(Pop::Devices)) }
    if right_w > 200.0 {
        let v = app.volume;
        let g = match v { 0 => '\u{E74F}', 1..=33 => '\u{E993}', 34..=66 => '\u{E994}', _ => '\u{E995}' };
        let mute = ui.icon_button("mute", g, tool(3.0), 15.0, INK2, if v == 0 { "Unmute" } else { "Mute" });
        if mute.clicked { out.push(Act::Volume(if v == 0 { 60 } else { 0 }, true)) }
        let s = rect(tool(4.0).x + 2.0, b.cy() - 2.0, 78.0, 4.0);
        let over = rect(tool(3.0).x, b.y, 130.0, BAR).has(ui.input.mouse);
        if over && ui.input.wheel != 0.0 { out.push(Act::Volume((v as f32 + ui.input.wheel * 4.0).clamp(0.0, 100.0) as u8, true)) }
        let (nv, _, tb, g) = ui.slider("volume", s, v as f32 / 100.0, INK.a(0.85));
        ui.fill(rect(tb.0 - 4.0 - 2.0 * g, tb.1 - 4.0 - 2.0 * g, 8.0 + 4.0 * g, 8.0 + 4.0 * g), 6.0, WHITE);
        if let Some(n) = nv { out.push(Act::Volume((n * 100.0).round() as u8, ui.input.released)) }
    }
}

/// A song's title, which opens its album. Only the words are the link, so the rest of a row still plays the song.
fn title(ui: &mut Ui, app: &App, k: Id, t: &Track, r: Rect, f: Font, c: Color, out: &mut Out) {
    ui.text(&t.name, r, f, c);
    let to = View::Detail(Kind::Album, t.album.id.clone());
    if t.local || t.album.id.is_empty() || app.view == to && !app.immersive { return }
    let w = ui.m.width(&t.name, f).min(r.w);
    let h = ui.button(k, rect(r.x, r.y, w + 2.0, r.h));
    let a = ui.anim(k ^ 1, h.hover as u32 as f32, 26.0, 1.0);
    let px = f.size10 as f32 / 10.0;
    ui.fill(rect(r.x, (r.cy() + px * 0.58).round(), w, (px / 18.0).round().max(1.0)), 0.0, c.a(c.3 * a));
    if h.clicked { out.push(Act::Go(to)) }
}

/// Clickable artist names on one line.
fn artists(ui: &mut Ui, tag: &str, t: &Track, x: f32, y: f32, w: f32, out: &mut Out) {
    let mut cx = x;
    for (i, a) in t.artists.iter().enumerate() {
        let s = if i + 1 < t.artists.len() { format!("{}, ", a.name) } else { a.name.clone() };
        let room = x + w - cx;
        if room < 16.0 { break }
        let sw = (ui.m.width(&s, SMALL) + 1.0).min(room);
        let r = rect(cx, y, sw, 18.0);
        let k = id(tag, i + 40);
        let h = if a.id.is_empty() { Resp::default() } else { ui.button(k, r) };
        let v = ui.anim(k ^ 1, h.hover as u32 as f32, 26.0, 1.0);
        ui.text(&s, r, SMALL, INK2.mix(WHITE, v));
        if h.clicked { out.push(Act::Go(View::Detail(Kind::Artist, a.id.clone()))) }
        cx += sw;
    }
}

/// Title and visualizer beads over the bare scene.
fn poster(ui: &mut Ui, app: &App, l: &mut Local, shown: f32, out: &mut Out) {
    let Some(t) = &app.now else { return };
    ui.alpha = l.deep;
    let y = ui.h - BAR - 132.0 + (1.0 - l.deep) * 40.0;
    let x = 44.0;
    let big = ui.w > 1100.0;
    ui.fade(rect(0.0, ui.h - 330.0, ui.w, 330.0), 0.0, Color(0.0, 0.0, 0.0, 0.0), Color(0.0, 0.0, 0.0, 0.46), false);
    title(ui, app, id("postertitle", 0), t, rect(x, y, ui.w - 2.0 * x, 58.0), if big { font(48, 650) } else { font(36, 650) }, WHITE, out);
    ui.text(&t.by(), rect(x + 2.0, y + 58.0, ui.w - 2.0 * x, 28.0), font(18, 400), INK2);

    ui.alpha = l.deep * shown;
    let n = VIZ_NAMES.len();
    let r = rect((ui.w - (n as f32 * 46.0 + 10.0)) / 2.0, GAP - (1.0 - shown) * 70.0, n as f32 * 46.0 + 10.0, 48.0);
    let slot = |i: usize| rect(r.x + 5.0 + i as f32 * 46.0 + 3.0, r.y + 4.0, 40.0, 40.0);
    let d = ui.droplet(id("beads", 0), slot(app.cfg.viz));
    ui.pane(Pane { bevel: 16.0, depth: 24.0, frost: 0.5, shadow: 0.25, ..Default::default() }.add(r, 24.0).lens(d, 20.0, 1.0));
    ui.hit(id("beadbar", 0), r);
    for i in 0..n {
        let s = slot(i);
        let k = id("bead", i);
        let h = ui.button(k, s);
        let a = ui.anim(k ^ 1, (h.hover || i == app.cfg.viz) as u32 as f32, 24.0, 1.0);
        ui.mark(i, s.inset(10.0), INK2.mix(WHITE, a));
        ui.tooltip(k, h.hover, VIZ_NAMES[i], s);
        if h.clicked { out.push(Act::Viz(i)) }
    }
    ui.alpha = 1.0;
}

fn popover(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    let open = ui.anim(id("popopen", 0), app.pop.is_some() as u32 as f32, 24.0, 0.8);
    if let Some(p) = &app.pop { ui.last_pop = Some(p.clone()) }
    if !matches!(app.pop, Some(Pop::AddTo(..))) && l.adding.take().is_some() && ui.focus == id("addfind", 0) { ui.focus = 0 }
    if open < 0.02 {
        ui.last_pop = None;
        return;
    }
    let Some(p) = ui.last_pop.clone() else { return };
    ui.layer = Layer::Pop;
    let alpha = std::mem::replace(&mut ui.alpha, open.min(1.0));
    let live = app.pop.is_some();
    // Anything outside the popover closes it.
    if live && ui.hit(id("scrim", 0), rect(0.0, 0.0, ui.w, ui.h)).clicked { out.push(Act::Close) }
    let foot = ui.h - GAP - BAR - 14.0;
    let (cx, cw) = content_x(ui);
    let w0 = cw.min(1080.0);
    let edge = lerp(cx + (cw + w0) / 2.0, (ui.w + (ui.w - 2.0 * GAP).min(980.0)) / 2.0, l.deep);
    let grow = |r: Rect| { let s = 0.94 + 0.06 * open; rect(r.right() - r.w * s, r.bottom() - r.h * s, r.w * s, r.h * s) };
    let glass = |ui: &mut Ui, r: Rect, lens: Option<Rect>| {
        let mut g = Pane { bevel: 20.0, depth: 32.0, frost: 0.88, tint: [0.05, 0.055, 0.07, 0.46], shadow: 0.5, ..Default::default() }.add(grow(r), 26.0);
        if let Some(d) = lens { g = g.lens(d, 18.0, 1.0) }
        ui.pane(g);
        ui.hit(id("popbody", 0), r);
        ui.pop_at = r;
    };
    match p {
        Pop::Viz => {
            let n = VIZ_NAMES.len();
            let r = rect(edge - 340.0, foot - (n as f32 * 56.0 + 16.0), 340.0, n as f32 * 56.0 + 16.0);
            let row = |i: usize| rect(r.x + 8.0, r.y + 8.0 + i as f32 * 56.0, r.w - 16.0, 54.0);
            let d = ui.droplet(id("vizsel", 0), row(app.cfg.viz));
            glass(ui, r, Some(d));
            for i in 0..n {
                let b = row(i);
                let h = ui.button(id("vizrow", i), b);
                let a = ui.anim(id("vizrow", i) ^ 1, (h.hover && i != app.cfg.viz) as u32 as f32, 24.0, 1.0);
                ui.fill(b, 18.0, WHITE.a(0.07 * a));
                ui.mark(i, rect(b.x + 16.0, b.cy() - 11.0, 22.0, 22.0), if i == app.cfg.viz { WHITE } else { INK2 });
                ui.text(VIZ_NAMES[i], rect(b.x + 54.0, b.y + 8.0, 200.0, 20.0), STRONG, INK);
                ui.text(VIZ_BLURB[i], rect(b.x + 54.0, b.y + 27.0, b.w - 60.0, 18.0), SMALL, INK2);
                if h.clicked && live { out.push(Act::Viz(i)) }
            }
        }
        Pop::Queue => {
            let next = app.next_up();
            let n = next.len();
            let hh = (n.min(12) as f32 * 52.0 + 60.0).max(130.0).min(foot - 70.0);
            let r = rect(edge - 440.0, foot - hh, 440.0, hh);
            glass(ui, r, None);
            ui.text("Next up", rect(r.x + 20.0, r.y + 12.0, 200.0, 30.0), STRONG, INK);
            // Of an album or playlist, Spotify only tells the songs that come soon.
            let count = if app.gathering() { "Getting the rest…".into() } else if next.whole() && n > 0 { if n == 1 { "1 song".into() } else { format!("{n} songs") } } else { String::new() };
            ui.text_in(&count, rect(r.right() - 200.0, r.y + 12.0, 180.0, 30.0), SMALL, INK2, Align::Right);
            let area = rect(r.x + 8.0, r.y + 48.0, r.w - 16.0, r.h - 58.0);
            if n == 0 {
                ui.para("Nothing queued. Right-click a song to add it here.", rect(r.x + 20.0, r.y + 52.0, r.w - 40.0, 50.0), BODY, INK2, 2);
            }
            let off = ui.scroller("queue", area, n as f32 * 52.0);
            ui.push(area);
            for i in (off / 52.0) as usize..(((off + area.h) / 52.0) as usize + 1).min(n) {
                let Some(t) = next.get(i) else { break };
                let b = rect(area.x, area.y + i as f32 * 52.0 - off, area.w, 50.0);
                let k = id("q", i);
                let h = ui.button(k, b);
                let was = std::mem::replace(&mut ui.group, k);
                let a = ui.anim(k ^ 1, h.within as u32 as f32, 24.0, 1.0);
                ui.fill(b, 16.0, WHITE.a(0.07 * a));
                ui.image(&t.thumb, 96, rect(b.x + 8.0, b.y + 6.0, 38.0, 38.0), 9.0);
                title(ui, app, k ^ 0xA3, t, rect(b.x + 58.0, b.y + 6.0, b.w - 222.0, 20.0), STRONG, INK, out);
                if next.can_rise(i) && ui.icon_button(&format!("q{i}top"), '\u{E74A}', rect(b.right() - 124.0, b.cy() - 16.0, 32.0, 32.0), 14.0, INK2.a(0.45 + 0.55 * a), "Play next").clicked && live { out.push(Act::Rise(i)) }
                if a > 0.05 && live {
                    plus(ui, app, &format!("q{i}add"), t, rect(b.right() - 158.0, b.cy() - 16.0, 32.0, 32.0), INK2.a(a), out);
                    more(ui, &format!("q{i}more"), t, rect(b.right() - 38.0, b.cy() - 16.0, 32.0, 32.0), INK2.a(a), Some(i), out);
                }
                if live && ui.input.right && b.has(ui.input.mouse) && area.has(ui.input.mouse) { out.push(menu(t, ui.input.mouse, Some(i))) }
                ui.group = was;
                ui.text(&t.by(), rect(b.x + 58.0, b.y + 25.0, b.w - 222.0, 18.0), SMALL, INK2);
                ui.text_in(&time(t.ms), rect(b.right() - 90.0, b.y, 48.0, b.h), SMALL, INK3, Align::Right);
                if h.clicked && live { out.push(Act::Jump(i)) }
            }
            ui.unclip();
            ui.scrollbar("queue", area, n as f32 * 52.0);
        }
        Pop::Devices => {
            let local = app.demo();
            // Until this PC is linked, how to do that comes first.
            let pair = app.solo == Solo::Pair;
            let top = if pair { 304.0 } else { 0.0 };
            // In a low window, only as many devices as fit under the title bar.
            let n = app.devices.len().min(((foot - 12.0 - top - 104.0) / 52.0).max(0.0) as usize);
            let hh = top + if pair && n == 0 { 12.0 } else { 60.0 + n.max(1) as f32 * 52.0 } + if local { 0.0 } else { 44.0 };
            let r = rect(edge - 340.0, foot - hh, 340.0, hh);
            glass(ui, r, None);
            if pair {
                let (x, w) = (r.x + 20.0, r.w - 40.0);
                ui.text("One step left: link this PC", rect(x, r.y + 14.0, w, 30.0), HEAD, INK);
                ui.para("Your key is in place. Spotify also wants this PC linked to your account, once, from its own app.", rect(x, r.y + 48.0, w, 40.0), SMALL, INK2, 2);
                for (i, s) in ["Open Spotify here or on your phone", "Play any song, then open its device list", "Pick “Dashify”"].into_iter().enumerate() {
                    let y = r.y + 96.0 + i as f32 * 28.0;
                    ui.fill(rect(x, y + 2.0, 22.0, 22.0), 11.0, WHITE.a(0.12));
                    ui.text_in(&(i + 1).to_string(), rect(x, y + 2.0, 22.0, 22.0), SMALL, INK, Align::Center);
                    ui.text(s, rect(x + 32.0, y, w - 32.0, 26.0), BODY, INK);
                }
                if ui.pill("openspot", "Open Spotify on this PC", None, x, r.y + 188.0, true).0.clicked && live { out.push(Act::Url("spotify:".into())) }
                let s = app.waiting().map(|s| format!("Then “{s}” starts here.")).unwrap_or("After that, it signs in by itself.".into());
                ui.text(&s, rect(x, r.y + 236.0, w, 20.0), SMALL, INK2);
                // Spotify's apps rule Soloist out for some accounts, and nothing here can change that.
                ui.para(if n > 0 { "Shows as unavailable? Open the Spotify app on this PC, then pick this PC below to play through it." }
                    else { "Shows as unavailable? Open the Spotify app on this PC. It then appears here, and you can play through it." }, rect(x, r.y + 260.0, w, 36.0), SMALL, INK2, 2);
            }
            let r = rect(r.x, r.y + top, r.w, r.h - top);
            if !pair || n > 0 { ui.text(if pair { "Or play on" } else { "Play on" }, rect(r.x + 20.0, r.y + 12.0, 200.0, 30.0), STRONG, INK) }
            if pair && n == 0 {
            } else if local {
                ui.para("Demo mode plays its own generated music on this PC.", rect(r.x + 20.0, r.y + 50.0, r.w - 40.0, 44.0), BODY, INK2, 2);
            } else if n == 0 {
                ui.para(if app.devices_busy { "Looking for devices…" } else { "No devices found. Open Spotify on a phone, speaker or PC." }, rect(r.x + 20.0, r.y + 50.0, r.w - 40.0, 44.0), BODY, INK2, 2);
            }
            for (i, d) in app.devices.iter().take(n).enumerate() {
                let b = rect(r.x + 8.0, r.y + 48.0 + i as f32 * 52.0, r.w - 16.0, 50.0);
                let h = ui.button(id("dev", i), b);
                let a = ui.anim(id("dev", i) ^ 1, h.hover as u32 as f32, 24.0, 1.0);
                ui.fill(b, 16.0, WHITE.a(0.07 * a));
                let g = match d.kind.as_str() { "Smartphone" | "Tablet" => '\u{E8EA}', "Speaker" | "AVR" | "STB" => '\u{E7F5}', "TV" => '\u{E7F4}', _ => '\u{E977}' };
                ui.icon(g, rect(b.x + 12.0, b.y, 24.0, b.h), 17.0, if d.active { l.hue() } else { INK2 });
                let own = d.name == soloist::NAME;
                ui.text(if own { "This PC" } else { &d.name }, rect(b.x + 48.0, b.y, b.w - 60.0, b.h), if d.active { STRONG } else { BODY }, if d.active { l.hue() } else { INK });
                if h.clicked && live { out.push(Act::Device(d.clone())) }
            }
            if !local && link(ui, "devmore", if pair { "Playback settings" } else { "Set up playback on this PC" }, r.x + 20.0, r.bottom() - 40.0, l.hue()) { out.push(Act::Go(View::Settings)) }
        }
        Pop::AddTo(t, at) => add_to(ui, app, l, &t, at, foot, live, glass, out),
        Pop::Menu(m) => song_menu(ui, app, &m, live, glass, out),
    }
    ui.alpha = alpha;
    ui.layer = Layer::Chrome;
}

/// Where a song can be sent, and what the address of that page starts and goes on with.
const SHARE: [(char, &str, &str, &str); 6] = [
    ('\u{E8BD}', "WhatsApp", "https://wa.me/?text=", ""),
    ('\u{E8BD}', "Telegram", "https://t.me/share/url?url=", "&text="),
    ('\u{E774}', "X", "https://twitter.com/intent/tweet?url=", "&text="),
    ('\u{E774}', "Reddit", "https://www.reddit.com/submit?url=", "&title="),
    ('\u{E774}', "Facebook", "https://www.facebook.com/sharer/sharer.php?u=", ""),
    ('\u{E715}', "Gmail", "https://mail.google.com/mail/?view=cm&fs=1&body=", "&su="),
];
const MENU: f32 = 264.0;

/// Everything that can be done with one song, in the order of Spotify's own menu.
fn song_menu(ui: &mut Ui, app: &App, m: &Menu, live: bool, glass: impl Fn(&mut Ui, Rect, Option<Rect>), out: &mut Out) {
    const LINE: f32 = 38.0;
    struct Item(char, String, Act, &'static str, bool);
    let item = |g: char, s: &str, a: Act| Item(g, s.into(), a, "", false);
    let page = |p: Sheet| Act::Open(Pop::Menu(Box::new(Menu { page: p, ..m.clone() })));
    let t = &m.t;
    let track = t.uri.strip_prefix("spotify:track:");
    let artists: Vec<&Link> = t.artists.iter().filter(|a| !a.id.is_empty()).collect();
    let to = |a: &Link| Act::Go(View::Detail(Kind::Artist, a.id.clone()));
    let mut groups: Vec<Vec<Item>> = vec![vec![], vec![], vec![]];
    match (m.page, track) {
        (Sheet::Artists, _) => groups[1].extend(artists.iter().map(|a| item('\u{E77B}', &a.name, to(a)))),
        (Sheet::Share, Some(id)) => {
            let url = format!("https://open.spotify.com/track/{id}");
            let embed = format!(r#"<iframe style="border-radius: 12px" src="https://open.spotify.com/embed/track/{id}" width="100%" height="152" frameborder="0" allowfullscreen="" allow="autoplay; clipboard-write; encrypted-media; fullscreen; picture-in-picture" loading="lazy"></iframe>"#);
            groups[1] = vec![
                item('\u{E71B}', "Copy link", Act::Copy(url.clone(), "Link copied")),
                item('\u{E943}', "Copy embed code", Act::Copy(embed, "Embed code copied")),
                item('\u{E8C8}', "Copy Spotify URI", Act::Copy(t.uri.clone(), "Spotify URI copied")),
            ];
            let words = enc(&format!("{} by {}", t.name, t.by()));
            groups[2].extend(SHARE.iter().map(|(g, s, a, b)| item(*g, s, Act::Url(format!("{a}{}{b}{}", enc(&url), if b.is_empty() { "" } else { &words })))));
        }
        _ => {
            if app.listable(t) {
                groups[0].push(item('\u{E710}', "Add to playlist", Act::Open(Pop::AddTo(Box::new(t.clone()), m.at))));
                // On a page of one of your own playlists, its songs can also go straight out.
                if let View::Detail(Kind::Playlist, list) = &app.view && app.yours(list) && app.holds(list, &t.uri) == Some(true) && !app.immersive && m.queue.is_none() {
                    groups[0].push(item('\u{E74D}', "Remove from this playlist", if app.may_edit() { Act::Put { list: list.clone(), track: Box::new(t.clone()), on: false } } else { Act::Open(Pop::AddTo(Box::new(t.clone()), m.at)) }));
                }
                let s = app.saved.get(&t.uri).copied().unwrap_or(false);
                groups[0].push(item(if s { '\u{EB52}' } else { '\u{EB51}' }, if s { "Remove from Liked Songs" } else { "Save to Liked Songs" }, Act::Heart(t.uri.clone(), Some(t.clone()))));
            }
            if app.demo() || addable(t) { groups[0].push(item('\u{E8F4}', "Add to queue", Act::Enqueue(t.clone()))) }
            // The queue may have moved on since the menu opened.
            let next = app.next_up();
            if let Some(i) = m.queue.and_then(|i| (0..=i).rev().find(|i| next.get(*i).is_some_and(|n| n.uri == t.uri))) && next.can_drop(i) { groups[0].push(item('\u{E738}', "Remove from queue", Act::Unqueue(i))) }
            match artists[..] {
                [] => {}
                [a] => groups[1].push(item('\u{E77B}', "Go to artist", to(a))),
                _ => groups[1].push(Item('\u{E77B}', "Go to artist".into(), page(Sheet::Artists), "", true)),
            }
            if !t.album.id.is_empty() { groups[1].push(item('\u{E93C}', "Go to album", Act::Go(View::Detail(Kind::Album, t.album.id.clone())))) }
            if let Some(id) = track {
                groups[2].push(Item('\u{E72D}', "Share".into(), page(Sheet::Share), "", true));
                groups[2].push(Item('\u{E8A7}', "Open in Spotify".into(), Act::InSpotify(id.into()), "For song radio, credits and Jam", false));
            }
        }
    }
    groups.retain(|g| !g.is_empty());
    let back = m.page != Sheet::All;
    let tall = |i: &Item| if i.3.is_empty() { LINE } else { LINE + 14.0 };
    let rows: f32 = groups.iter().flatten().map(tall).sum();
    let hh = 14.0 + rows + groups.len().saturating_sub(1) as f32 * 11.0 + if back { LINE + 11.0 } else { 0.0 } + if groups.is_empty() { 58.0 } else { 0.0 };
    let r = rect(m.at.0.min(ui.w - MENU - 12.0).max(12.0), m.at.1.min(ui.h - hh - 12.0).max(12.0), MENU, hh);
    glass(ui, r, None);
    if groups.is_empty() { ui.para("This is a file on a PC, so Spotify has no options for it.", rect(r.x + 20.0, r.y + 14.0, r.w - 40.0, 44.0), BODY, INK2, 2) }
    let line = |ui: &mut Ui, y: f32| ui.fill(rect(r.x + 18.0, y + 5.0, r.w - 36.0, 1.0), 0.0, WHITE.a(0.10));
    let mut y = r.y + 7.0;
    if back {
        let b = rect(r.x + 7.0, y, r.w - 14.0, LINE);
        let h = ui.button(id("menuback", 0), b);
        let a = ui.anim(id("menuback", 1), h.hover as u32 as f32, 28.0, 1.0);
        ui.fill(b, 17.0, WHITE.a(0.10 * a));
        ui.icon('\u{E76B}', rect(b.x + 12.0, b.y, 20.0, b.h), 11.0, INK2.mix(INK, a));
        ui.text(if m.page == Sheet::Share { "Share" } else { "Go to artist" }, rect(b.x + 44.0, b.y, b.w - 50.0, b.h), STRONG, INK);
        if h.clicked && live { out.push(page(Sheet::All)) }
        y += LINE;
        line(ui, y);
        y += 11.0;
    }
    let (mut n, last) = (m.page as usize * 20, groups.len().saturating_sub(1));
    for (j, g) in groups.into_iter().enumerate() {
        for i in g {
            let b = rect(r.x + 7.0, y, r.w - 14.0, tall(&i));
            let h = ui.button(id("menu", n), b);
            let a = ui.anim(id("menu", n) ^ 1, h.hover as u32 as f32, 28.0, 1.0);
            ui.fill(b, 17.0, WHITE.a(0.10 * a));
            ui.icon(i.0, rect(b.x + 12.0, b.y, 20.0, LINE), 14.0, INK2.mix(INK, a));
            ui.text(&i.1, rect(b.x + 44.0, b.y, b.w - if i.4 { 72.0 } else { 54.0 }, LINE), BODY, INK);
            if !i.3.is_empty() { ui.text(i.3, rect(b.x + 44.0, b.y + LINE - 10.0, b.w - 54.0, 18.0), SMALL, INK2) }
            if i.4 { ui.icon('\u{E76C}', rect(b.right() - 28.0, b.y, 16.0, b.h), 10.0, INK2.mix(INK, a)) }
            if h.clicked && live {
                // Another page of the menu takes its place. Anything else closes it.
                if !i.4 { out.push(Act::Close) }
                out.push(i.2);
            }
            (y, n) = (y + b.h, n + 1);
        }
        if j < last { line(ui, y) }
        y += 11.0;
    }
}

/// The button that opens a song's menu.
fn more(ui: &mut Ui, name: &str, t: &Track, r: Rect, c: Color, queue: Option<usize>, out: &mut Out) {
    if ui.icon_button(name, '\u{E712}', r, 14.0, c, "More").clicked { out.push(menu(t, (r.right() - MENU, r.bottom() + 4.0), queue)) }
}
fn menu(t: &Track, at: (f32, f32), queue: Option<usize>) -> Act {
    Act::Open(Pop::Menu(Box::new(Menu { t: t.clone(), at, page: Sheet::All, queue })))
}

/// Your playlists, with a mark on those that have this song. Pressing one puts it in or takes it out.
#[allow(clippy::too_many_arguments)]
fn add_to(ui: &mut Ui, app: &App, l: &mut Local, t: &Track, at: (f32, f32), foot: f32, live: bool, glass: impl Fn(&mut Ui, Rect, Option<Rect>), out: &mut Out) {
    const LINE: f32 = 48.0;
    const W: f32 = 330.0;
    let may = app.may_edit();
    let own: Vec<&Card> = app.playlists.items.iter().filter(|c| c.mine).collect();
    let hh = if may { (170.0 + own.len().clamp(1, 7) as f32 * LINE).min(foot - 60.0) } else { 250.0 };
    let r = rect(at.0.min(ui.w - W - 12.0).max(12.0), (at.1 + 6.0).min(foot - hh).max(52.0), W, hh);
    glass(ui, r, None);
    let (x, w) = (r.x + 20.0, W - 40.0);
    ui.text("Add to playlist", rect(x, r.y + 12.0, w, 24.0), STRONG, INK);
    ui.text(&format!("{}  ·  {}", t.name, t.by()), rect(x, r.y + 35.0, w, 18.0), SMALL, INK2);

    if !may {
        let wait = app.lists.granting();
        let s = if wait { "Say yes on the page that opened in your browser. This list opens here right after." } else { "Dashify needs your permission to change playlists. Spotify asks once, in your browser. Your sign-in and everything else here stay as they are." };
        ui.para(s, rect(x, r.y + 64.0, w, 76.0), BODY, INK2, 4);
        if let Some(e) = &app.lists.refused && !wait { ui.para(e, rect(x, r.bottom() - 54.0, w, 44.0), SMALL, AMBER, 2) }
        if wait { ui.text("Waiting for your browser…", rect(x, r.y + 128.0, w - 60.0, 32.0), BODY, INK3); }
        let y = r.y + 152.0;
        if wait {
            if link(ui, "noleave", "Cancel", x, y + 6.0, l.hue()) && live { out.push(Act::NoLeave) }
        } else if ui.pill("leave", "Allow on Spotify", None, x, y, true).0.clicked && live { out.push(Act::Leave) }
        return;
    }

    let fk = id("addfind", 0);
    if live && l.adding.as_ref() != Some(&t.uri) {
        l.adding = Some(t.uri.clone());
        l.add.clear();
        ui.focus = fk;
        ui.scroll.insert(id("addlist", 0), (0.0, 0.0));
    }
    if live && ui.focus == fk && ui.input.keys.iter().any(|k| k.0 == Key::Escape) { out.push(Act::Close) }
    let before = l.add.clone();
    let enter = input(ui, "addfind", rect(r.x + 12.0, r.y + 62.0, W - 24.0, 40.0), &mut l.add, "Find a playlist or name a new one", false);
    if l.add != before { ui.scroll.insert(id("addlist", 0), (0.0, 0.0)); }
    let typed = l.add.trim().to_string();
    let shown: Vec<&Card> = if typed.is_empty() { own.clone() } else { matching(own.iter().map(|c| c.name.as_str()), &typed).into_iter().map(|i| own[i]).collect() };
    let put = |c: &Card, on: bool| Act::Put { list: c.id.clone(), track: Box::new(t.clone()), on };
    let name = if typed.is_empty() { t.name.clone() } else { typed.clone() };
    if enter && live && !typed.is_empty() {
        out.push(match shown.first() { Some(c) => put(c, true), None => Act::MakeList(name.clone(), Box::new(t.clone())) });
        l.add.clear();
    }

    let line = |ui: &mut Ui, k: Id, b: Rect| {
        let h = ui.button(k, b);
        let a = ui.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
        ui.fill(b, 18.0, WHITE.a(0.08 * a));
        h
    };
    let b = rect(r.x + 8.0, r.y + 108.0, W - 16.0, 46.0);
    let h = line(ui, id("addnew", 0), b);
    let sq = rect(b.x + 6.0, b.y + 5.0, 36.0, 36.0);
    ui.fill(sq, 10.0, WHITE.a(0.09));
    ui.icon('\u{E710}', sq, 14.0, l.hue());
    ui.text("New playlist", rect(b.x + 54.0, b.y + 5.0, b.w - 66.0, 20.0), BODY, INK);
    ui.text(if app.lists.making() { "Making it…" } else { &name }, rect(b.x + 54.0, b.y + 24.0, b.w - 66.0, 17.0), SMALL, INK2);
    if h.clicked && live { out.push(Act::MakeList(name, Box::new(t.clone()))); l.add.clear() }

    let area = rect(r.x, b.bottom() + 4.0, W, r.bottom() - b.bottom() - 12.0);
    let n = shown.len();
    let off = ui.scroller("addlist", area, n as f32 * LINE);
    let still = ui.scroll.get(&id("addlist", 0)).is_none_or(|s| (s.0 - s.1).abs() < 1.0);
    ui.push(area);
    let z = ((off + area.h) / LINE) as usize + 1;
    for (i, c) in shown.iter().enumerate().take(z).skip((off / LINE) as usize) {
        let b = rect(r.x + 8.0, area.y + i as f32 * LINE - off, W - 16.0, 46.0);
        let h = line(ui, id("addto", i), b);
        ui.image(&c.cover, 96, rect(b.x + 6.0, b.y + 5.0, 36.0, 36.0), 10.0);
        let (has, busy) = (app.holds(&c.id, &t.uri) == Some(true), app.lists.moving(&c.id, &t.uri));
        // Marks are looked up for what is on screen, once the list stands still.
        if live && still && app.curious(c, &t.uri) { out.push(Act::Look(c.id.clone())) }
        ui.text(&c.name, rect(b.x + 54.0, b.y + 5.0, b.w - 100.0, 20.0), BODY, INK);
        let songs = if c.total == 1 { "1 song".to_string() } else { format!("{} songs", c.total) };
        let sub = if has && h.hover { "Press to remove".into() } else if c.sub == "Playlist" { songs } else { format!("{songs}  ·  {}", c.sub) };
        ui.text(&sub, rect(b.x + 54.0, b.y + 24.0, b.w - 100.0, 17.0), SMALL, INK2);
        let m = rect(b.right() - 40.0, b.y, 28.0, b.h);
        if busy { ui.text_in("…", m, STRONG, INK2, Align::Center) }
        else if has { ui.icon(if h.hover { '\u{E74D}' } else { '\u{E73E}' }, m, 14.0, if h.hover { INK } else { l.hue() }) }
        else if h.hover { ui.icon('\u{E710}', m, 14.0, INK) }
        if h.clicked && live && !busy { out.push(put(c, !has)) }
    }
    ui.unclip();
    let f = &app.playlists;
    let rest = f.next.is_some() && f.error.is_none();
    if live && rest && !f.busy && (!typed.is_empty() || z + 6 >= n) { out.push(Act::MorePlaylists) }
    if n == 0 {
        let s = if rest { "Loading…".into() } else { feed_note(f, if typed.is_empty() { "You have no playlists of your own yet." } else { "None of your playlists has that name. Press Enter to make it." }).0 };
        ui.para(&s, rect(x, area.y + 4.0, w, 38.0), SMALL, INK3, 2);
    }
    ui.scrollbar("addlist", area, n as f32 * LINE);
}
/// The button that opens the list of your playlists for a song.
fn plus(ui: &mut Ui, app: &App, name: &str, t: &Track, r: Rect, c: Color, out: &mut Out) {
    if app.listable(t) && ui.icon_button(name, '\u{E710}', r, 14.0, c, "Add to playlist").clicked {
        out.push(Act::Open(Pop::AddTo(Box::new(t.clone()), (r.x, r.bottom()))));
    }
}

fn toast(ui: &mut Ui, app: &App, l: &Local, out: &mut Out) {
    let show = app.toast.as_ref().is_some_and(|t| t.1.elapsed() < app.toast_time());
    if let Some(t) = &app.toast { ui.last_toast = t.0.clone() }
    let a = ui.anim(id("toast", 0), show as u32 as f32, 16.0, 0.75);
    if a < 0.02 { return }
    let s = ui.last_toast.clone();
    ui.layer = Layer::Pop;
    ui.alpha = a.min(1.0);
    let undo = if show && app.lists.undo.is_some() { ui.m.width("Undo", STRONG) + 30.0 } else { 0.0 };
    let w = (ui.m.width(&s, BODY) + 48.0 + undo).min(ui.w - 40.0);
    let mut r = rect((ui.w - w) / 2.0, ui.h - GAP - BAR - 22.0 - 44.0 * a, w, 44.0);
    // An open popover would show through, so the message moves to the side with more room.
    let p = ui.pop_at;
    if app.pop.is_some() && r.x < p.right() + 12.0 && p.x < r.right() + 12.0 && p.bottom() > r.y - 8.0 {
        let (left, right) = (p.x - 24.0, ui.w - p.right() - 24.0);
        r.w = w.min(left.max(right));
        r.x = if left > right { p.x - 12.0 - r.w } else { p.right() + 12.0 };
    }
    ui.pane(Pane { bevel: 14.0, depth: 22.0, frost: 0.9, tint: [0.05, 0.055, 0.07, 0.5], ..Default::default() }.add(r, 22.0));
    ui.text_in(&s, rect(r.x + 14.0, r.y + 6.0, r.w - 28.0 - undo, r.h - 12.0), BODY, INK, Align::Center);
    if undo > 0.0 {
        let b = rect(r.right() - undo - 12.0, r.y + 6.0, undo + 6.0, r.h - 12.0);
        let h = ui.button(id("undo", 0), b);
        if h.hover { ui.fill(b, 16.0, WHITE.a(0.12)) }
        ui.text_in("Undo", b, STRONG, l.hue(), Align::Center);
        if h.clicked { out.push(Act::Undo) }
    }
    ui.alpha = 1.0;
    ui.layer = Layer::Chrome;
}

// ---- pages ----

fn page(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    let (x, w) = content_x(ui);
    let r = rect(x, 0.0, w, ui.h);
    let c = Ctx { x: x + 14.0, w: w - 30.0, r };
    match &app.view {
        View::Home => home(ui, app, l, &c, out),
        View::Liked => liked(ui, app, l, &c, out),
        View::Albums => shelf(ui, app, l, &c, "Albums", &app.albums, "Albums you save on Spotify show up here.", out),
        View::Artists => shelf(ui, app, l, &c, "Artists", &app.artists, "Artists you follow on Spotify show up here.", out),
        View::Detail(k, i) => detail(ui, app, l, &c, *k, i, out),
        View::Search => results(ui, app, l, &c, out),
        View::Picks => picks(ui, app, l, &c, out),
        View::Settings => settings(ui, app, l, &c, out),
        View::Welcome => {}
    }
}
struct Ctx {
    x: f32,
    w: f32,
    r: Rect,
}

fn feed_note<T>(f: &Feed<T>, empty: &str) -> (String, bool) {
    match &f.error {
        Some(e) => (e.clone(), true),
        None if f.busy || !f.loaded => ("Loading…".into(), false),
        None => (empty.into(), false),
    }
}
fn link(ui: &mut Ui, name: &str, label: &str, x: f32, y: f32, c: Color) -> bool {
    let k = id(name, 0);
    let r = rect(x, y, ui.m.width(label, STRONG) + 2.0, 26.0);
    let h = ui.button(k, r);
    let a = ui.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
    ui.text(label, r, STRONG, c);
    ui.fill(rect(r.x, r.bottom() - 4.0, (r.w - 2.0) * a, 1.0), 0.0, c.a(a));
    h.clicked
}
fn note(ui: &mut Ui, s: &str, retry: bool, x: f32, y: f32, w: f32, v: &View, hue: Color, out: &mut Out) {
    ui.para(s, rect(x, y, w, 60.0), BODY, INK2, 3);
    if retry && link(ui, "retry", "Try again", x, y + 46.0, hue) { out.push(Act::Retry(v.clone())) }
}
/// Tiny live equaliser marking what is playing.
fn bars(ui: &mut Ui, r: Rect, l: &Local, on: bool) {
    let w = 2.5;
    for i in 0..4 {
        let h = if on { (3.0 + l.bands[i] * (r.h - 2.0)).min(r.h) } else { 3.0 };
        ui.fill(rect(r.x + i as f32 * 3.8, r.bottom() - h, w, h), w / 2.0, l.hue());
    }
}

const ROW: f32 = 58.0;
/// One track. `n` is the number shown; returns via actions.
fn track_row(ui: &mut Ui, app: &App, l: &Local, tag: &str, i: usize, t: &Track, b: Rect, wide: bool, play: impl FnOnce() -> Act, out: &mut Out) {
    let k = id(tag, i);
    let h = ui.button(k, b);
    let was = std::mem::replace(&mut ui.group, k);
    let a = ui.anim(k ^ 1, h.within as u32 as f32, 26.0, 1.0);
    let now = app.now.as_ref().is_some_and(|n| n.uri == t.uri);
    ui.fill(b, 16.0, WHITE.a(0.075 * a + if now { 0.05 } else { 0.0 }));
    let c = if now { l.hue() } else { INK };
    let art = rect(b.x + 9.0, b.y + 8.0, b.h - 16.0, b.h - 16.0);
    ui.image(&t.thumb, 96, art, 9.0);
    if now {
        ui.fill(art, 9.0, Color(0.0, 0.0, 0.0, 0.55));
        bars(ui, rect(art.cx() - 7.0, art.cy() - 7.0, 14.0, 14.0), l, app.playing);
    } else if a > 0.02 {
        ui.fill(art, 9.0, Color(0.0, 0.0, 0.0, 0.5 * a));
        ui.icon('\u{F5B0}', art, 14.0, WHITE.a(a));
    }
    let tx = art.right() + 14.0;
    let end = b.right() - 14.0;
    let (alb, name_w) = if wide && b.w > 620.0 { (Some(b.x + b.w * 0.56), b.w * 0.56 - (tx - b.x) - 24.0) } else { (None, end - tx - 164.0) };
    let dim = if t.local { 0.5 } else { 1.0 };
    title(ui, app, k ^ 0xA3, t, rect(tx, b.y + b.h / 2.0 - 20.0, name_w, 21.0), STRONG, c.a(dim), out);
    let mut ax = tx;
    if t.explicit {
        ui.fill(rect(tx, b.cy() + 4.5, 13.0, 13.0), 3.0, WHITE.a(0.28));
        ui.text_in("E", rect(tx, b.cy() + 4.0, 13.0, 13.0), font(9, 700), Color(0.05, 0.06, 0.08, 1.0), Align::Center);
        ax += 19.0;
    }
    let art_tag = format!("{tag}{i}");
    artists(ui, &art_tag, t, ax, b.cy() + 2.0, name_w - (ax - tx), out);
    if let Some(x) = alb {
        let r = rect(x, b.cy() - 10.0, (ui.m.width(&t.album.name, BODY) + 2.0).min(end - x - 178.0), 20.0);
        let ah = ui.button(k ^ 0xA1, r);
        ui.text(&t.album.name, r, BODY, if ah.hover { INK } else { INK2 });
        if ah.clicked && !t.album.id.is_empty() { out.push(Act::Go(View::Detail(Kind::Album, t.album.id.clone()))) }
    }
    ui.text_in(&time(t.ms), rect(end - 86.0, b.y, 50.0, b.h), BODY, INK3, Align::Right);
    let s = app.saved.get(&t.uri).copied();
    if s == Some(true) || a > 0.05 {
        let hr = rect(end - 126.0, b.cy() - 16.0, 32.0, 32.0);
        let hh = ui.button(k ^ 0xA2, hr);
        let on = s == Some(true);
        ui.icon(if on { '\u{EB52}' } else { '\u{EB51}' }, hr, 14.0, if on { l.hue() } else if hh.hover { WHITE } else { INK2.a(a) });
        if hh.clicked { out.push(Act::Heart(t.uri.clone(), Some(t.clone()))) }
    }
    if a > 0.05 {
        plus(ui, app, &format!("{tag}{i}add"), t, rect(end - 160.0, b.cy() - 16.0, 32.0, 32.0), INK2.a(a), out);
        more(ui, &format!("{tag}{i}more"), t, rect(end - 26.0, b.cy() - 16.0, 32.0, 32.0), INK2.a(a), None, out);
    }
    ui.group = was;
    if h.clicked && !t.local { out.push(if now { Act::Toggle } else { play() }) }
    if ui.input.right && !l.edit && b.has(ui.input.mouse) && ui.visible(rect(ui.input.mouse.0, ui.input.mouse.1, 1.0, 1.0)) && app.pop.is_none() {
        out.push(menu(t, ui.input.mouse, None));
    }
}

/// Cover card used by every grid.
fn card(ui: &mut Ui, app: &App, l: &Local, tag: &str, i: usize, c: &Card, r: Rect, out: &mut Out) {
    if !ui.visible(r) { return }
    let k = id(tag, i);
    let h = ui.button(k, r);
    let was = std::mem::replace(&mut ui.group, k);
    let a = ui.anim(k ^ 1, h.within as u32 as f32, 20.0, 0.9);
    ui.fill(r, 22.0, WHITE.a(0.075 * a));
    let round = c.kind == Kind::Artist;
    let s = r.w - 20.0;
    let art = rect(r.x + 10.0, r.y + 10.0, s, s);
    let rad = if round { s / 2.0 } else { 16.0 };
    ui.image(&c.cover, 320, art, rad);
    ui.stroke(art.inset(0.5), rad - 0.5, WHITE.a(0.10 + 0.10 * a), 1.0);
    let live = !app.context.is_empty() && app.context == c.uri;
    let ty = art.bottom() + 10.0;
    let al = if round { Align::Center } else { Align::Left };
    ui.text_in(&c.name, rect(r.x + 12.0, ty, r.w - 24.0, 20.0), STRONG, if live { l.hue() } else { INK }, al);
    ui.text_in(&c.sub, rect(r.x + 12.0, ty + 20.0, r.w - 24.0, 18.0), SMALL, INK2, al);
    // Play rises out of the cover
    let b = rect(art.right() - 50.0, art.bottom() - 50.0 + 8.0 * (1.0 - a), 42.0, 42.0);
    let mut hit = Resp::default();
    if a > 0.03 || live {
        let v = if live { 1.0 } else { a };
        hit = ui.button(k ^ 0xB1, b);
        let z = ui.anim(k ^ 0xB2, if hit.hover { 1.08 } else { 1.0 }, 28.0, 0.55);
        let q = b.scaled(z);
        ui.fill(rect(q.x, q.y + 3.0, q.w, q.h), 22.0, Color(0.0, 0.0, 0.0, 0.25 * v));
        ui.fill(q, 22.0, INK.a(0.95 * v));
        ui.icon(if live && app.playing { '\u{F8AE}' } else { '\u{F5B0}' }, q, 15.0, Color(0.05, 0.06, 0.08, v));
    }
    ui.group = was;
    if hit.clicked { out.push(if live { Act::Toggle } else { Act::PlayCard(c.clone()) }) } else if h.clicked { out.push(Act::Go(View::Detail(c.kind, c.id.clone()))) }
}
const CARD_EXTRA: f32 = 38.0;
fn columns(w: f32) -> (usize, f32) {
    let n = ((w + 8.0) / 186.0).floor().max(2.0) as usize;
    (n, (w - 8.0 * (n as f32 - 1.0)) / n as f32)
}
/// A grid of cards from `y`; only the visible part is drawn. Returns its height.
fn grid(ui: &mut Ui, app: &App, l: &Local, tag: &str, cards: &[Card], x: f32, y: f32, w: f32, out: &mut Out) -> f32 {
    let (n, cw) = columns(w);
    let ch = cw + CARD_EXTRA + 12.0;
    let rows = cards.len().div_ceil(n);
    let first = ((-y) / ch).floor().max(0.0) as usize;
    let last = (((ui.h - y) / ch).ceil().max(0.0) as usize).min(rows);
    for row in first..last {
        for col in 0..n {
            let i = row * n + col;
            if let Some(c) = cards.get(i) {
                card(ui, app, l, tag, i, c, rect(x + col as f32 * (cw + 8.0), y + row as f32 * ch, cw, ch - 8.0), out);
            }
        }
    }
    rows as f32 * ch
}

fn greeting() -> &'static str {
    let h = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wHour;
    match h { 5..=11 => "Good morning", 12..=17 => "Good afternoon", _ => "Good evening" }
}

// ---- home blocks ----

const HEADER: f32 = 52.0;
const PICK: f32 = 96.0;

fn block_name(app: &App, w: &What) -> String {
    match w {
        What::Quick => "Shortcuts".into(),
        What::Picks => "Daily picks".into(),
        What::Recent => "Recently played".into(),
        What::Repeat => "On repeat this month".into(),
        What::TopArtists => "Artists you keep coming back to".into(),
        What::Liked => "Liked Songs".into(),
        What::Playlists => "Your playlists".into(),
        What::Albums => "Your albums".into(),
        What::Visuals => "Visualizers".into(),
        What::Pin(k, id) => app.card_of(*k, id).map(|c| c.name.clone()).unwrap_or("Pinned".into()),
    }
}
/// Recently played songs folded into the albums they came from.
fn recent_albums(app: &App) -> Vec<Card> {
    let mut seen = HashSet::new();
    app.recent.items.iter().filter(|t| !t.album.id.is_empty() && seen.insert(&t.album.id)).map(|t| Card {
        kind: Kind::Album, id: t.album.id.clone(), uri: app.uri_of(Kind::Album, &t.album.id), name: t.album.name.clone(), sub: t.by(),
        cover: if t.cover.is_empty() { t.thumb.clone() } else { t.cover.clone() }, total: 0, mine: true,
    }).collect()
}
fn quick_shape(app: &App, size: Size, w: f32) -> (usize, usize) {
    let n = (((w + 10.0) / 230.0) as usize).clamp(1, 4);
    let rows = match size { Size::Half => 3, Size::Wide => 2, Size::Tall => 4 };
    (n, (app.playlists.items.len() + 1).min(n * rows))
}
fn list_shape(n: usize, size: Size, w: f32) -> (usize, usize) {
    let cols = if w > 760.0 { 2 } else { 1 };
    (cols, n.min(match size { Size::Half => 5, Size::Wide => 4 * cols, Size::Tall => 8 * cols }))
}
fn pick_shape(n: usize, size: Size, w: f32) -> (usize, usize) {
    let cols = if w > 760.0 { 2 } else { 1 };
    (cols, n.min(match size { Size::Half => 3, Size::Wide => 2 * cols, Size::Tall => 99 }))
}
/// Picks worth showing: everything Spotify has, or hasn't been asked about yet.
fn shown(d: &claude::Day) -> Vec<usize> {
    (0..d.picks.len()).filter(|i| d.picks[*i].track.is_some() || !d.picks[*i].looked).collect()
}
/// How tall a block is at a given width. Pure, so the page can be laid out before it is drawn.
fn block_height(app: &App, m: &Module, w: f32) -> f32 {
    let inner = w - 36.0;
    let (cols, cw) = columns(inner + 20.0);
    let cards = |n: usize| HEADER + if n == 0 { 74.0 } else { n.div_ceil(cols).min(if m.size == Size::Tall { 2 } else { 1 }) as f32 * (cw + CARD_EXTRA + 12.0) + 4.0 };
    let songs = |n: usize| { let (c, n) = list_shape(n, m.size, inner); HEADER + if n == 0 { 74.0 } else { n.div_ceil(c) as f32 * ROW + 12.0 } };
    match &m.what {
        What::Quick => { let (c, n) = quick_shape(app, m.size, w); n.div_ceil(c) as f32 * 70.0 - 8.0 }
        What::Recent => cards(recent_albums(app).len()),
        What::TopArtists => cards(app.top_artists.items.len()),
        What::Playlists => cards(app.playlists.items.len()),
        What::Albums => cards(app.albums.items.len()),
        What::Repeat => songs(app.top_tracks.items.len()),
        What::Liked => songs(app.liked.items.len()),
        What::Visuals => HEADER + if inner > 760.0 { 88.0 } else { 172.0 },
        What::Picks => match app.book.days.first() {
            _ if app.picking => HEADER + 26.0 + 2.0 * PICK + 12.0,
            Some(d) if !shown(d).is_empty() => { let (c, n) = pick_shape(shown(d).len(), m.size, inner); HEADER + 26.0 + n.div_ceil(c) as f32 * PICK + 12.0 }
            _ => HEADER + 118.0,
        },
        What::Pin(k, id) => 148.0 + if m.size != Size::Tall { 0.0 } else {
            match app.details.get(&(*k, id.clone())) {
                Some(d) if !d.tracks.items.is_empty() => { let (c, n) = list_shape(d.tracks.items.len(), Size::Tall, inner); n.div_ceil(c) as f32 * ROW + 12.0 }
                Some(d) if !d.albums.items.is_empty() => cw + CARD_EXTRA + 16.0,
                _ => 0.0,
            }
        },
    }
}
/// Places blocks top to bottom; two halves in a row share it. Returns their places and the total height.
fn arrange(app: &App, home: &[Module], w: f32) -> (Vec<Rect>, f32) {
    let split = w >= 720.0;
    let half = (w - 14.0) / 2.0;
    let is_half = |i: usize| split && home.get(i).is_some_and(|m| m.size == Size::Half);
    let (mut at, mut y, mut i) = (vec![], 0.0, 0);
    while i < home.len() {
        let mut h = block_height(app, &home[i], if is_half(i) { half } else { w });
        if is_half(i) && is_half(i + 1) {
            h = h.max(block_height(app, &home[i + 1], half));
            at.push(rect(0.0, y, half, h));
            at.push(rect(half + 14.0, y, half, h));
            i += 1;
        } else {
            at.push(rect(0.0, y, if is_half(i) { half } else { w }, h));
        }
        y += h + 14.0;
        i += 1;
    }
    (at, y)
}

fn home(ui: &mut Ui, app: &App, l: &mut Local, c: &Ctx, out: &mut Out) {
    let key = "home";
    let est = *ui.heights.get(key).unwrap_or(&2000.0);
    let off = ui.scroller(key, c.r, est);
    let y0 = TOP - off + 62.0;
    let mouse = ui.input.mouse;
    if !ui.input.down && !ui.input.released { l.drag = None }

    // While a block is in the hand, the others make room where it would land.
    let mut order = app.cfg.home.clone();
    let mut held: Option<Rect> = None;
    if let Some(d) = &l.drag && let Some(i) = order.iter().position(|m| m.what == d.what) {
        let m = order.remove(i);
        let (was, _) = arrange(app, &app.cfg.home, c.w);
        let r = rect(mouse.0 - d.grab.0, mouse.1 - d.grab.1, was[i].w, was[i].h);
        let (cx, cy) = (r.cx() - c.x, r.cy() - y0);
        let best = (0..=order.len()).map(|j| {
            let mut o = order.clone();
            o.insert(j, m.clone());
            let s = arrange(app, &o, c.w).0[j];
            (j, (s.cx() - cx).powi(2) + (s.cy() - cy).powi(2))
        }).min_by(|a, b| a.1.total_cmp(&b.1)).map(|b| b.0).unwrap_or(0);
        order.insert(best, m);
        held = Some(r);
        // Holding a block at the edge scrolls the page.
        let push = (mouse.1 - (ui.h - BAR - 90.0)).max(0.0) - (TOP + 20.0 - mouse.1).max(0.0);
        if push != 0.0 && let Some(s) = ui.scroll.get_mut(&id(key, 0)) {
            s.1 += push.clamp(-90.0, 90.0) * ui.dt * 14.0;
            ui.moving = true;
        }
    }
    let (at, total) = arrange(app, &order, c.w);

    ui.push(c.r);
    ui.text(greeting(), rect(c.x, y0 - 62.0, c.w, 44.0), TITLE, INK);
    let ew = ui.m.width("Edit", STRONG) + 66.0;
    if !l.edit && ui.pill("homeedit", "Edit", Some('\u{E70F}'), c.x + c.w - ew, y0 - 61.0, false).0.clicked { l.edit = true }

    if order.is_empty() && !l.edit {
        ui.text("Your home page is empty. Choose Edit to add blocks.", rect(c.x, y0 + 20.0, c.w, 26.0), BODY, INK2);
    }
    let mut lifted = None;
    for (m, slot) in order.iter().zip(&at) {
        let k = id(&m.what.key(), 77);
        if let (Some(r), true) = (held, l.drag.as_ref().is_some_and(|d| d.what == m.what)) {
            let g = ui.droplet(k ^ 0x900, rect(c.x + slot.x, y0 + slot.y, slot.w, slot.h));
            ui.fill(g, 28.0, WHITE.a(0.05));
            ui.stroke(g.inset(0.75), 27.0, l.hue().a(0.55), 1.5);
            for (j, v) in [r.x - c.x, r.y - y0, r.w, r.h].into_iter().enumerate() { ui.place(k ^ (j as u64 + 1), v) }
            lifted = Some((m.clone(), r));
            continue;
        }
        let e = |ui: &mut Ui, j: u64, v: f32| ui.anim(k ^ j, v, 17.0, 0.86);
        let r = rect(c.x + e(ui, 1, slot.x), y0 + e(ui, 2, slot.y), e(ui, 3, slot.w), e(ui, 4, slot.h));
        if ui.visible(r) { framed(ui, app, l, m, r, out) }
    }
    ui.unclip();

    let mut room = BAR + 40.0;
    if l.edit { room += tray(ui, app, l, c, out) }
    if let Some((m, r)) = lifted {
        // In the hand a block is a slab of glass above the page.
        ui.layer = Layer::Chrome;
        let r = r.scaled(1.012);
        ui.pane(Pane { bevel: 22.0, depth: 34.0, frost: 0.8, shadow: 0.55, ..Default::default() }.add(r, 28.0));
        ui.push(c.r);
        framed(ui, app, l, &m, r, out);
        ui.unclip();
        ui.layer = Layer::Page;
        if ui.input.released {
            if order != app.cfg.home { out.push(Act::Arrange(order)) }
            l.drag = None;
        }
    }
    let total = TOP + 62.0 + total + room;
    ui.heights.insert(key.into(), total);
    ui.scrollbar(key, scroll_track(ui, c), total);
}

/// Blocks not on the page, one click away. Returns the room it takes at the bottom.
fn tray(ui: &mut Ui, app: &App, l: &mut Local, c: &Ctx, out: &mut Out) -> f32 {
    let off: Vec<What> = What::ALL.into_iter().filter(|w| !app.cfg.home.iter().any(|m| m.what == *w)).collect();
    let names: Vec<(String, f32)> = off.iter().map(|w| { let n = block_name(app, w); let t = ui.m.width(&n, STRONG) + 54.0; (n, t) }).collect();
    let w = c.w.min(1000.0);
    // Chips wrap; count the lines before drawing the glass they sit on.
    let (mut x, mut line, mut at) = (0.0, 0, vec![]);
    for (_, cw) in &names {
        if x > 0.0 && x + cw > w - 36.0 { (x, line) = (0.0, line + 1) }
        at.push((x, line));
        x += cw + 8.0;
    }
    let h = 66.0 + if names.is_empty() { 0.0 } else { (line + 1) as f32 * 46.0 };
    ui.layer = Layer::Chrome;
    let r = rect(c.x + (c.w - w) / 2.0, ui.h - GAP - BAR - 12.0 - h, w, h);
    ui.pane(Pane { bevel: 18.0, depth: 28.0, frost: 0.85, shadow: 0.35, ..Default::default() }.add(r, 26.0));
    ui.hit(id("tray", 0), r);
    let (dw, rw) = (ui.m.width("Done", STRONG) + 40.0, ui.m.width("Reset", STRONG) + 40.0);
    if ui.pill("homereset", "Reset", None, r.right() - 12.0 - dw - 8.0 - rw, r.y + 12.0, false).0.clicked { out.push(Act::Arrange(default_home())) }
    if ui.pill("homedone", "Done", None, r.right() - 12.0 - dw, r.y + 12.0, true).0.clicked { l.edit = false }
    ui.para("Drag blocks to move them. To pin a playlist, album or artist, open it and choose Pin to Home.", rect(r.x + 20.0, r.y + 14.0, r.w - dw - rw - 60.0, 40.0), BODY, INK2, 2);
    for (i, (n, cw)) in names.iter().enumerate() {
        let b = rect(r.x + 18.0 + at[i].0, r.y + 62.0 + at[i].1 as f32 * 46.0, *cw, 38.0);
        let k = id(n, 78);
        let v = ui.button(k, b);
        let a = ui.anim(k ^ 1, v.hover as u32 as f32, 24.0, 1.0);
        ui.fill(b, 19.0, WHITE.a(0.10 + 0.08 * a));
        ui.icon('\u{E710}', rect(b.x + 12.0, b.y, 16.0, b.h), 11.0, INK2.mix(WHITE, a));
        ui.text(n, rect(b.x + 36.0, b.y, b.w - 40.0, b.h), STRONG, INK);
        if v.clicked {
            let mut o = app.cfg.home.clone();
            o.push(Module { what: off[i].clone(), size: if off[i] == What::Picks { Size::Wide } else { Size::Half } });
            out.push(Act::Arrange(o));
            // Follow the new block to the end of the page.
            if let Some(s) = ui.scroll.get_mut(&id("home", 0)) { s.1 = 1e6 }
        }
    }
    ui.layer = Layer::Page;
    h + 12.0
}

/// A block with its backing and, while editing, its handles.
fn framed(ui: &mut Ui, app: &App, l: &mut Local, m: &Module, r: Rect, out: &mut Out) {
    let lifted = ui.layer == Layer::Chrome;
    if m.what != What::Quick && !lifted {
        ui.fade(r, 28.0, WHITE.a(0.075), WHITE.a(0.03), false);
        ui.stroke(r.inset(0.5), 27.5, WHITE.a(0.085), 1.0);
    }
    ui.push(r);
    let was = ui.alpha;
    let e = ui.anim(id("homeediting", 0), l.edit as u32 as f32, 16.0, 1.0);
    ui.alpha = was * (1.0 - 0.55 * e);
    block(ui, app, l, m, r, out);
    ui.alpha = was;
    if l.edit {
        let k = id(&m.what.key(), 79);
        let h = ui.button(k, r);
        if ui.active == k && ui.input.down && l.drag.is_none() {
            l.drag = Some(Drag { what: m.what.clone(), grab: (ui.input.mouse.0 - r.x, ui.input.mouse.1 - r.y) });
        }
        let was = std::mem::replace(&mut ui.group, k);
        let a = ui.anim(k ^ 1, (h.within || lifted) as u32 as f32, 24.0, 1.0);
        ui.fill(r, 28.0, Color(0.0, 0.0, 0.0, 0.16 * e));
        if !lifted { ui.stroke(r.inset(0.75), 27.0, WHITE.a((0.14 + 0.22 * a) * e), 1.5) }
        let b = rect(r.x + 8.0, r.y + 8.0, r.w - 16.0, 46.0);
        ui.fill(b, 23.0, Color(0.09, 0.10, 0.12, 0.94 * e));
        ui.icon('\u{E76F}', rect(b.x + 12.0, b.y, 20.0, b.h), 14.0, INK2.mix(WHITE, a));
        let sizes = m.what.sizes();
        let labels: Vec<&str> = sizes.iter().map(|s| s.name()).collect();
        let sw = labels.iter().map(|s| ui.m.width(s, STRONG) + 34.0).sum::<f32>() + 8.0;
        let tight = b.w < sw + 190.0;
        ui.text(&block_name(app, &m.what), rect(b.x + 42.0, b.y, b.w - 90.0 - if tight { 0.0 } else { sw }, b.h), STRONG, INK);
        let now = sizes.iter().position(|s| *s == m.size).unwrap_or(0);
        let change = |f: &dyn Fn(&mut Vec<Module>, usize)| { let mut o = app.cfg.home.clone(); if let Some(i) = o.iter().position(|x| x.what == m.what) { f(&mut o, i) } o };
        let seg = if tight { rect(r.x + 8.0, r.y + 60.0, sw, 40.0) } else { rect(b.right() - 46.0 - sw, b.y + 3.0, sw, 40.0) };
        if let Some(i) = ui.segmented(&format!("size{}", m.what.key()), seg.x, seg.y, &labels, now) { out.push(Act::Arrange(change(&|o, at| o[at].size = sizes[i]))) }
        if ui.icon_button(&format!("off{}", m.what.key()), '\u{E711}', rect(b.right() - 42.0, b.y + 4.0, 38.0, 38.0), 12.0, INK, "Remove").clicked { out.push(Act::Arrange(change(&|o, at| { o.remove(at); }))) }
        ui.group = was;
    }
    ui.unclip();
}

fn block(ui: &mut Ui, app: &App, l: &Local, m: &Module, r: Rect, out: &mut Out) {
    let (x, w) = (r.x + 18.0, r.w - 36.0);
    let tag = m.what.key();
    let y = r.y + HEADER;
    // Header, with a way to the whole list where there is one.
    let more = match &m.what { What::Liked => Some(View::Liked), What::Albums => Some(View::Albums), What::TopArtists => Some(View::Artists), What::Picks => Some(View::Picks), _ => None };
    if !matches!(m.what, What::Quick | What::Pin(..)) {
        let mw = if more.is_some() { ui.m.width("Show all", STRONG) + 14.0 } else { 0.0 };
        ui.text(&block_name(app, &m.what), rect(x, r.y + 12.0, w - mw, 30.0), HEAD, INK);
        if let Some(v) = more && link(ui, &format!("all{tag}"), "Show all", x + w - mw + 12.0, r.y + 14.0, INK2) { out.push(Act::Go(v)) }
    }
    let cards = |ui: &mut Ui, list: &[Card], (s, retry): (String, bool), out: &mut Out| {
        if list.is_empty() { return note(ui, &s, retry, x, y, w, &View::Home, l.hue(), out) }
        let n = columns(w + 20.0).0 * if m.size == Size::Tall { 2 } else { 1 };
        grid(ui, app, l, &tag, &list[..list.len().min(n)], x - 10.0, y - 6.0, w + 20.0, out);
    };
    let songs = |ui: &mut Ui, list: &[Track], size: Size, y: f32, ctx: Option<&str>, out: &mut Out| {
        let (cols, n) = list_shape(list.len(), size, w);
        let (cw, rows) = ((w + 16.0 - 16.0 * (cols as f32 - 1.0)) / cols as f32, n.div_ceil(cols).max(1));
        for (i, t) in list[..n].iter().enumerate() {
            let b = rect(x - 8.0 + (i / rows) as f32 * (cw + 16.0), y + (i % rows) as f32 * ROW, cw, ROW - 2.0);
            if ui.visible(b) { track_row(ui, app, l, &tag, i, t, b, false, || match m.what {
                What::Liked => Act::PlayLiked { genre: None, first: Some(t.uri.clone()), mix: false },
                _ => Act::Play { tracks: list.to_vec(), at: i, context: ctx.map(str::to_string) },
            }, out) }
        }
    };
    match &m.what {
        What::Quick => {
            let (n, count) = quick_shape(app, m.size, r.w);
            let tw = (r.w - 10.0 * (n as f32 - 1.0)) / n as f32;
            for i in 0..count {
                let b = rect(r.x + (i % n) as f32 * (tw + 10.0), r.y + (i / n) as f32 * 70.0, tw, 62.0);
                let k = id("tile", i);
                let h = ui.button(k, b);
                let a = ui.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
                ui.fill(b, 18.0, WHITE.a(0.085 + 0.06 * a));
                ui.stroke(b.inset(0.5), 17.5, WHITE.a(0.07 + 0.07 * a), 1.0);
                let art = rect(b.x + 7.0, b.y + 7.0, 48.0, 48.0);
                let list = i.checked_sub(1).map(|i| &app.playlists.items[i]);
                match list {
                    None => {
                        ui.fade(art, 12.0, l.hue(), l.hue().mix(Color(0.1, 0.12, 0.3, 1.0), 0.75), false);
                        ui.icon('\u{EB52}', art, 18.0, WHITE);
                    }
                    Some(t) => ui.image(&t.cover, 96, art, 12.0),
                }
                ui.text(list.map(|t| t.name.as_str()).unwrap_or("Liked Songs"), rect(art.right() + 12.0, b.y, tw - 80.0, b.h), STRONG, INK);
                if h.clicked { out.push(Act::Go(list.map(|t| View::Detail(Kind::Playlist, t.id.clone())).unwrap_or(View::Liked))) }
            }
        }
        What::Recent => cards(ui, &recent_albums(app), feed_note(&app.recent, "Play something and it will show up here."), out),
        What::TopArtists => cards(ui, &app.top_artists.items, feed_note(&app.top_artists, "Listen for a few days and your favourites show up here."), out),
        What::Playlists => cards(ui, &app.playlists.items, feed_note(&app.playlists, "Playlists you make on Spotify show up here."), out),
        What::Albums => cards(ui, &app.albums.items, feed_note(&app.albums, "Albums you save on Spotify show up here."), out),
        What::Repeat | What::Liked => {
            let (f, empty) = if m.what == What::Liked { (&app.liked, "Songs you like on Spotify show up here.") } else { (&app.top_tracks, "Listen for a few days and your favourites show up here.") };
            if f.items.is_empty() {
                let (s, retry) = feed_note(f, empty);
                note(ui, &s, retry, x, y, w, &View::Home, l.hue(), out);
            } else { songs(ui, &f.items, m.size, y - 2.0, None, out) }
        }
        What::Visuals => {
            let cols = if w > 760.0 { 6 } else { 3 };
            let bw = (w - 10.0 * (cols as f32 - 1.0)) / cols as f32;
            for (i, name) in VIZ_NAMES.iter().enumerate() {
                let b = rect(x + (i % cols) as f32 * (bw + 10.0), y + (i / cols) as f32 * 82.0, bw, 72.0);
                let k = id("hviz", i);
                let (h, on) = (ui.button(k, b), i == app.cfg.viz);
                let a = ui.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
                ui.fill(b, 20.0, WHITE.a(if on { 0.18 } else { 0.07 } + 0.06 * a));
                if on { ui.stroke(b.inset(0.75), 19.0, l.hue().a(0.8), 1.5) }
                ui.mark(i, rect(b.cx() - 12.0, b.y + 12.0, 24.0, 24.0), if on { WHITE } else { INK2 });
                ui.text_in(name, rect(b.x, b.y + 42.0, b.w, 20.0), SMALL, if on { INK } else { INK2 }, Align::Center);
                if h.clicked { out.push(Act::Viz(i)) }
            }
        }
        What::Picks => picks_block(ui, app, l, m, x, y, w, out),
        What::Pin(k, pid) => {
            let art = rect(x - 2.0, r.y + 16.0, 116.0, 116.0);
            let Some(c) = app.card_of(*k, pid) else {
                ui.image("", 320, art, 18.0);
                let gone = app.details.get(&(*k, pid.clone())).is_some_and(|d| d.tracks.error.is_some() || d.albums.error.is_some());
                ui.text(if gone { "This isn't available right now." } else { "Loading…" }, rect(art.right() + 18.0, art.y, w - 140.0, art.h), BODY, INK2);
                return;
            };
            let h = ui.button(id(&tag, 1), rect(r.x, r.y, r.w, 148.0));
            let rad = if *k == Kind::Artist { 58.0 } else { 18.0 };
            ui.image(&c.cover, 320, art, rad);
            ui.stroke(art.inset(0.5), rad - 0.5, WHITE.a(0.12 + 0.12 * h.hover as u32 as f32), 1.0);
            let tx = art.right() + 18.0;
            ui.text(&c.sub, rect(tx, r.y + 22.0, x + w - tx, 18.0), SMALL, INK2);
            ui.text(&c.name, rect(tx, r.y + 40.0, x + w - tx, 34.0), font(22, 650), INK);
            let live = !c.uri.is_empty() && app.context == c.uri;
            let on = live && app.playing;
            let p = ui.pill(&format!("play{tag}"), if on { "Pause" } else { "Play" }, Some(if on { '\u{F8AE}' } else { '\u{F5B0}' }), tx, r.y + 86.0, true).0;
            if p.clicked { out.push(if live { Act::Toggle } else { Act::PlayCard(c.clone()) }) } else if h.clicked { out.push(Act::Go(View::Detail(*k, pid.clone()))) }
            if m.size == Size::Tall && let Some(d) = app.details.get(&(*k, pid.clone())) {
                if !d.tracks.items.is_empty() {
                    songs(ui, &d.tracks.items, Size::Tall, r.y + 148.0, Some(&c.uri), out);
                } else if !d.albums.items.is_empty() {
                    let n = columns(w + 20.0).0.min(d.albums.items.len());
                    grid(ui, app, l, &tag, &d.albums.items[..n], x - 10.0, r.y + 146.0, w + 20.0, out);
                }
            }
        }
    }
}

// ---- Claude's picks ----

/// What stands between the listener and today's set, if anything: a sentence, a button and its action.
fn picks_need(app: &App) -> Option<(&'static str, &'static str)> {
    if app.demo() { return None }
    if !app.has_key() { return Some(("Claude can choose ten songs for you every day and tell you why each one is there. It needs your own Claude API key.", "Set it up")) }
    if !app.book.taste.ready() { return Some(("Claude is connected. Name a few artists or songs you love and it can start choosing.", "Describe your taste")) }
    None
}
fn picks_block(ui: &mut Ui, app: &App, l: &Local, m: &Module, x: f32, y: f32, w: f32, out: &mut Out) {
    if app.picking { return waiting(ui, x, y, w, 2) }
    if let Some(d) = app.book.days.first() && !shown(d).is_empty() {
        let line = if d.date == claude::today() { d.idea.clone() } else { format!("{}  ·  {}", claude::spoken(&d.date, false), d.idea) };
        ui.text(&line, rect(x, y - 8.0, w, 22.0), BODY, INK2);
        let list = shown(d);
        let (cols, n) = pick_shape(list.len(), m.size, w);
        let cw = (w + 16.0 - 16.0 * (cols as f32 - 1.0)) / cols as f32;
        let rows = n.div_ceil(cols).max(1);
        for (j, i) in list[..n].iter().enumerate() {
            let b = rect(x - 8.0 + (j / rows) as f32 * (cw + 16.0), y + 22.0 + (j % rows) as f32 * PICK, cw, PICK - 4.0);
            if ui.visible(b) { pick_row(ui, app, l, "hpick", 0, *i, b, out) }
        }
        return;
    }
    let (s, b) = picks_need(app).unwrap_or(match &app.pick_error {
        Some(e) => (e.as_str(), "Open Daily picks"),
        None => ("Today's songs aren't chosen yet.", "Open Daily picks"),
    });
    ui.para(s, rect(x, y - 4.0, w.min(620.0), 44.0), BODY, INK2, 2);
    if ui.pill("picksgo", b, None, x, y + 50.0, true).0.clicked { out.push(Act::Go(View::Picks)) }
}
/// Rows of light that breathe while Claude works.
fn waiting(ui: &mut Ui, x: f32, y: f32, w: f32, rows: usize) {
    ui.moving = true;
    ui.text("Claude is choosing today's songs. This can take a few minutes.", rect(x, y - 8.0, w, 22.0), BODY, INK2);
    for i in 0..rows {
        let b = rect(x - 8.0, y + 22.0 + i as f32 * PICK, w + 16.0, PICK - 8.0);
        let g = |p: f32| 0.05 + 0.05 * (0.5 + 0.5 * (ui.t * 2.2 - i as f32 * 0.7 - p).sin());
        let (a, z) = (g(0.0), g(1.6));
        ui.fade(b, 20.0, WHITE.a(a), WHITE.a(z), true);
        ui.fill(rect(b.x + 12.0, b.y + 12.0, 64.0, 64.0), 14.0, WHITE.a(a));
        ui.fill(rect(b.x + 92.0, b.y + 18.0, (b.w * 0.3).min(240.0), 12.0), 6.0, WHITE.a(z));
        ui.fill(rect(b.x + 92.0, b.y + 44.0, (b.w * 0.6).min(520.0), 9.0), 4.5, WHITE.a(a));
    }
}
/// One pick: cover, song, Claude's reason and the listener's verdict.
fn pick_row(ui: &mut Ui, app: &App, l: &Local, tag: &str, day: usize, i: usize, b: Rect, out: &mut Out) {
    let d = &app.book.days[day];
    let p = &d.picks[i];
    let k = id(tag, day * 100 + i);
    let h = ui.button(k, b);
    let was = std::mem::replace(&mut ui.group, k);
    let a = ui.anim(k ^ 1, h.within as u32 as f32, 26.0, 1.0);
    let now = p.track.as_ref().is_some_and(|t| app.now.as_ref().is_some_and(|n| n.uri == t.uri));
    ui.fill(b, 20.0, WHITE.a(0.075 * a + if now { 0.05 } else { 0.0 }));
    let s = b.h - 24.0;
    let art = rect(b.x + 12.0, b.y + 12.0, s, s);
    ui.image(p.track.as_ref().map(|t| if t.cover.is_empty() { t.thumb.as_str() } else { t.cover.as_str() }).unwrap_or(""), 192, art, 14.0);
    if now {
        ui.fill(art, 14.0, Color(0.0, 0.0, 0.0, 0.5));
        bars(ui, rect(art.cx() - 7.0, art.cy() - 7.0, 14.0, 14.0), l, app.playing);
    } else if a > 0.02 && p.track.is_some() {
        ui.fill(art, 14.0, Color(0.0, 0.0, 0.0, 0.45 * a));
        ui.icon('\u{F5B0}', art, 18.0, WHITE.a(a));
    }
    let tx = art.right() + 16.0;
    let vw = 5.0 * 34.0 + 6.0;
    let tw = b.right() - vw - 12.0 - tx;
    let named = p.track.as_ref().map(|t| (t.name.clone(), t.by())).unwrap_or((p.title.clone(), p.artist.clone()));
    let nw = ui.m.width(&named.0, STRONG).min(tw * 0.62);
    let (nr, nc) = (rect(tx, b.y + 10.0, nw + 2.0, 22.0), if now { l.hue() } else { INK });
    match &p.track { Some(t) => title(ui, app, k ^ 0xA3, t, nr, STRONG, nc, out), None => ui.text(&named.0, nr, STRONG, nc) }
    let year = if p.year > 0 { format!("{}  ·  {}", named.1, p.year) } else { named.1 };
    ui.text(&year, rect(tx + nw + 12.0, b.y + 10.0, (tw - nw - 12.0).max(0.0), 22.0), SMALL, INK2);
    ui.para(&p.why, rect(tx, b.y + 34.0, tw, b.h - 42.0), font(13, 400), INK.a(0.86), 3);

    let marks = [(Verdict::Loved, '\u{E8E1}', "Love it"), (Verdict::No, '\u{E8E0}', "Not for me"), (Verdict::Known, '\u{E73E}', "I know this one")];
    for (j, (v, g, tip)) in marks.into_iter().enumerate() {
        let on = p.verdict == v;
        let r = rect(b.right() - vw + 30.0 + j as f32 * 34.0, b.y + 6.0, 32.0, 32.0);
        if ui.icon_button(&format!("{tag}{day}.{i}.{j}"), g, r, 14.0, if on { l.hue() } else { INK2.a(0.45 + 0.55 * a) }, tip).clicked { out.push(Act::Judge { day, pick: i, verdict: v }) }
    }
    if let Some(t) = &p.track {
        plus(ui, app, &format!("{tag}{day}.{i}.add"), t, rect(b.right() - vw - 4.0, b.y + 6.0, 32.0, 32.0), INK2.a(0.45 + 0.55 * a), out);
        more(ui, &format!("{tag}{day}.{i}.more"), t, rect(b.right() - 44.0, b.y + 6.0, 32.0, 32.0), INK2.a(0.45 + 0.55 * a), None, out);
    }
    if !p.source.is_empty() {
        let site = p.source.split('/').nth(2).unwrap_or("Source").trim_start_matches("www.");
        let sw = ui.m.width(site, TINY).min(vw);
        let r = rect(b.right() - sw - 14.0, b.bottom() - 28.0, sw + 4.0, 20.0);
        let sk = id(tag, day * 100 + i) ^ 0xC1;
        let sh = ui.button(sk, r);
        ui.text(site, r, TINY, if sh.hover { WHITE } else { INK3 });
        ui.tooltip(sk, sh.hover, "Open the page Claude found this on", r);
        if sh.clicked { out.push(Act::Url(p.source.clone())) }
    }
    ui.group = was;
    if h.clicked && let Some(t) = &p.track {
        let list: Vec<Track> = d.picks.iter().filter_map(|p| p.track.clone()).collect();
        let at = list.iter().position(|x| x.uri == t.uri).unwrap_or(0);
        out.push(if now { Act::Toggle } else { Act::Play { tracks: list, at, context: None } });
    }
    if ui.input.right && !l.edit && b.has(ui.input.mouse) && ui.visible(rect(ui.input.mouse.0, ui.input.mouse.1, 1.0, 1.0)) && app.pop.is_none() && let Some(t) = &p.track {
        out.push(menu(t, ui.input.mouse, None));
    }
}

/// The dark pill text is typed into.
fn input(ui: &mut Ui, name: &str, r: Rect, value: &mut String, hint: &str, secret: bool) -> bool {
    let on = ui.anim(id(name, 5), (ui.focus == id(name, 0)) as u32 as f32, 24.0, 1.0);
    ui.fill(r, 22.0, Color(0.0, 0.0, 0.0, 0.24));
    ui.stroke(r.inset(0.5), 21.5, WHITE.a(0.16 + 0.22 * on), 1.0);
    ui.field_as(name, rect(r.x + 18.0, r.y + 4.0, r.w - 36.0, r.h - 8.0), value, hint, secret)
}
/// A box for a secret with its button, and what went wrong below. Returns whether it was sent, and the height used.
fn secret_form(ui: &mut Ui, names: (&str, &str), value: &mut String, hint: &str, label: &str, error: &Option<String>, x: f32, y: f32, w: f32) -> (bool, f32) {
    let bw = ui.m.width(label, STRONG) + 40.0;
    let enter = input(ui, names.0, rect(x, y, w - bw - 10.0, 42.0), value, hint, true);
    let p = ui.pill(names.1, label, None, x + w - bw, y, true).0;
    let mut h = 50.0;
    if let Some(e) = error {
        ui.para(e, rect(x, y + h, w, 36.0), SMALL, AMBER, 2);
        h += 38.0;
    }
    (enter || p.clicked, h)
}
fn solo_key_form(ui: &mut Ui, app: &App, l: &mut Local, x: f32, y: f32, w: f32, out: &mut Out) -> f32 {
    let label = if app.rekey_busy { "Saving…" } else { "Save key" };
    let (sent, h) = secret_form(ui, ("solokey", "solokeygo"), &mut l.solo_key, "Paste your Soloist API key", label, &app.rekey_error, x, y, w);
    if sent && !app.rekey_busy { out.push(Act::SoloKey(l.solo_key.clone())) }
    let get = "Get a key from Spotify";
    if link(ui, "solokeypage", get, x, y + h, l.hue()) { out.push(Act::Url(soloist::KEY_PAGE.into())) }
    let lx = x + ui.m.width(get, STRONG) + 26.0;
    if app.rekey && !app.rekey_busy && link(ui, "solokeyoff", "Cancel", lx, y + h, INK2) { out.push(Act::AskSoloKey(false)) }
    h + 30.0
}
fn key_form(ui: &mut Ui, app: &App, l: &mut Local, x: f32, y: f32, w: f32, out: &mut Out) -> f32 {
    let label = if app.key_busy { "Checking…" } else { "Connect" };
    let (sent, h) = secret_form(ui, ("claudekey", "claudego"), &mut l.key, "Paste your API key", label, &app.key_error, x, y, w);
    if sent && !app.key_busy { out.push(Act::ClaudeKey(l.key.clone())) }
    if app.has_key() { l.key.clear() }
    if link(ui, "claudepage", "Create a key in the Claude Console", x, y + h, l.hue()) { out.push(Act::Url(claude::KEY_PAGE.into())) }
    h + 30.0
}
/// Words as removable chips. Returns the one clicked away and the height used.
fn chips(ui: &mut Ui, name: &str, items: &[String], x: f32, y: f32, w: f32) -> (Option<usize>, f32) {
    let (mut cx, mut cy, mut gone) = (x, y, None);
    for (i, s) in items.iter().enumerate() {
        let cw = (ui.m.width(s, BODY) + 44.0).min(w);
        if cx > x && cx + cw > x + w { (cx, cy) = (x, cy + 42.0) }
        let b = rect(cx, cy, cw, 34.0);
        let k = id(name, i + 1);
        let h = ui.button(k, b);
        let a = ui.anim(k ^ 1, h.hover as u32 as f32, 24.0, 1.0);
        ui.fill(b, 17.0, WHITE.a(0.10 + 0.07 * a));
        ui.text(s, rect(b.x + 14.0, b.y, cw - 40.0, b.h), BODY, INK);
        ui.icon('\u{E711}', rect(b.right() - 27.0, b.y, 16.0, b.h), 9.0, INK2.mix(WHITE, a));
        ui.tooltip(k, h.hover, "Remove", b);
        if h.clicked { gone = Some(i) }
        cx += cw + 8.0;
    }
    (gone, if items.is_empty() { 0.0 } else { cy - y + 42.0 })
}
fn taste(ui: &mut Ui, app: &App, l: &mut Local, x: f32, mut y: f32, w: f32, out: &mut Out) -> f32 {
    let top = y;
    let t = &app.book.taste;
    let split = |s: &mut String, have: &[String]| -> Vec<String> {
        let mut o = have.to_vec();
        for p in std::mem::take(s).split([',', ';']).map(|p| p.trim().chars().take(120).collect::<String>()).filter(|p| !p.is_empty()) {
            if o.len() < 80 && !o.iter().any(|h| h.eq_ignore_ascii_case(&p)) { o.push(p) }
        }
        o
    };
    let mut new = t.clone();
    ui.text("Music you love", rect(x, y, w, 22.0), STRONG, INK);
    ui.text("Artists, songs, albums, scenes. Separate them with commas and press Enter.", rect(x, y + 21.0, w, 20.0), SMALL, INK2);
    y += 48.0;
    if input(ui, "love", rect(x, y, w, 44.0), &mut l.love, "Portishead, late Talk Talk, Pink Moon", false) { new.love = split(&mut l.love, &t.love) }
    y += 54.0;
    let (gone, h) = chips(ui, "lovechip", &t.love, x, y, w);
    if let Some(i) = gone { new.love.remove(i); }
    y += h + 14.0;
    ui.text("Leave out", rect(x, y, w, 22.0), STRONG, INK);
    y += 28.0;
    if input(ui, "avoid", rect(x, y, w, 44.0), &mut l.avoid, "Anything you never want to hear", false) { new.avoid = split(&mut l.avoid, &t.avoid) }
    y += 54.0;
    let (gone, h) = chips(ui, "avoidchip", &t.avoid, x, y, w);
    if let Some(i) = gone { new.avoid.remove(i); }
    y += h + 14.0;
    ui.text("In your own words", rect(x, y, w, 22.0), STRONG, INK);
    ui.text("When you listen, what gives you goosebumps, what you're curious about.", rect(x, y + 21.0, w, 20.0), SMALL, INK2);
    y += 48.0;
    let focused = ui.focus == id("about", 0);
    if !focused && !l.writing { l.about = t.about.clone() }
    let enter = input(ui, "about", rect(x, y, w, 44.0), &mut l.about, "I like it when a song takes its time", false);
    let still = ui.focus == id("about", 0);
    if (enter || l.writing && !still) && l.about != t.about { new.about = l.about.trim().chars().take(900).collect() }
    l.writing = still;
    y += 64.0;
    ui.text("How far to go", rect(x, y, w, 22.0), STRONG, INK);
    y += 30.0;
    if let Some(i) = ui.segmented("reach", x, y, &["Close to home", "Balanced", "Far out"], t.reach.min(2)) { new.reach = i }
    y += 54.0;
    if new != *t { out.push(Act::Taste(new)) }
    y - top
}

fn picks(ui: &mut Ui, app: &App, l: &mut Local, c: &Ctx, out: &mut Out) {
    let key = "picks";
    let est = *ui.heights.get(key).unwrap_or(&1600.0);
    let off = ui.scroller(key, c.r, est);
    ui.push(c.r);
    let mut y = TOP - off;
    let w = c.w.min(880.0);
    let ready = app.demo() || app.has_key() && app.book.taste.ready();
    ui.text("Daily picks", rect(c.x, y, w, 44.0), TITLE, INK);
    y += 58.0;

    if !app.demo() && !app.has_key() {
        ui.para("Every day Claude chooses ten songs for you, explains each one, and learns from what you thought of the last ones. It runs on your own Claude API key, billed by Anthropic to your account.", rect(c.x, y, w.min(680.0), 62.0), BODY, INK2, 3);
        y += 74.0;
        y += key_form(ui, app, l, c.x, y, w.min(560.0), out) + 26.0;
    }

    let today = app.book.days.first();
    if app.picking {
        waiting(ui, c.x, y + 8.0, w, 5);
        y += 5.0 * PICK + 50.0;
    } else if let Some(d) = today {
        let list = shown(d);
        let when = if d.date == claude::today() { "Today".to_string() } else { claude::spoken(&d.date, false) };
        ui.text(&when, rect(c.x, y, w, 20.0), SMALL, INK2);
        ui.text(&d.idea, rect(c.x - 1.0, y + 18.0, w, 40.0), font(28, 650), INK);
        ui.para(&d.note, rect(c.x, y + 62.0, w.min(680.0), 42.0), BODY, INK2, 2);
        y += 114.0;
        let play: Vec<Track> = list.iter().filter_map(|i| d.picks[*i].track.clone()).collect();
        let (p, pw) = ui.pill("pickplay", "Play all", Some('\u{F5B0}'), c.x, y, true);
        if p.clicked && !play.is_empty() { out.push(Act::Play { tracks: play, at: 0, context: None }) }
        let mut bx = c.x + pw + 10.0;
        if ready {
            let (p, pw) = ui.pill("picknew", if d.date == claude::today() { "Choose a new set" } else { "Choose today's set" }, None, bx, y, false);
            if p.clicked { out.push(Act::NewPicks) }
            bx += pw + 16.0;
        }
        let by = if app.demo() { "Sample picks about invented songs".into() } else if d.cost > 0.0 { format!("Chosen by Claude {} for about ${:.2}", d.model, d.cost.max(0.01)) } else { format!("Chosen by Claude {}", d.model) };
        ui.text(&by, rect(bx, y, c.x + w - bx, 42.0), SMALL, INK3);
        y += 56.0;
        if let Some(e) = &app.pick_error { ui.para(e, rect(c.x, y, w, 40.0), BODY, AMBER, 2); y += 48.0 }
        for i in list {
            let b = rect(c.x - 12.0, y, w + 24.0, PICK - 4.0);
            if ui.visible(b) { pick_row(ui, app, l, "pick", 0, i, b, out) }
            y += PICK;
        }
        let lost = d.picks.iter().filter(|p| p.looked && p.track.is_none()).count();
        if lost > 0 {
            ui.text(&format!("{lost} more {} on Spotify under the name Claude gave.", if lost == 1 { "song wasn't" } else { "songs weren't" }), rect(c.x, y + 4.0, w, 22.0), SMALL, INK3);
            y += 26.0;
        }
        y += 26.0;
    } else if ready {
        ui.para(app.pick_error.as_deref().unwrap_or("Claude knows what you like. Ask for the first set now; after that a new one is ready each day you open Dashify."), rect(c.x, y, w.min(680.0), 44.0), BODY, if app.pick_error.is_some() { AMBER } else { INK2 }, 2);
        if ui.pill("pickfirst", "Choose today's songs", None, c.x, y + 54.0, true).0.clicked { out.push(Act::NewPicks) }
        y += 126.0;
    }

    ui.text("Your taste", rect(c.x, y, w, 30.0), HEAD, INK);
    ui.para("Claude sees only what you write here and how you rated its picks. Spotify doesn't let apps give your library or listening history to an AI, so the more you say, the better this gets.", rect(c.x, y + 34.0, w.min(680.0), 44.0), SMALL, INK2, 2);
    y += 88.0;
    y += taste(ui, app, l, c.x, y, w.min(680.0), out) + 24.0;

    if app.book.days.len() > 1 {
        ui.text("Earlier sets", rect(c.x, y, w, 30.0), HEAD, INK);
        y += 42.0;
        for (n, d) in app.book.days.iter().enumerate().skip(1).take(14) {
            let loved = d.picks.iter().filter(|p| p.verdict == Verdict::Loved).count();
            ui.text(&d.idea, rect(c.x, y, w * 0.6, 22.0), STRONG, INK);
            let when = claude::spoken(&d.date, false);
            ui.text_in(&if loved > 0 { format!("{when}  ·  {loved} loved") } else { when }, rect(c.x + w * 0.6, y, w * 0.4, 22.0), SMALL, INK3, Align::Right);
            let names = d.picks.iter().map(|p| format!("{} by {}", p.title, p.artist)).collect::<Vec<_>>().join(",  ");
            ui.para(&names, rect(c.x, y + 24.0, w, 40.0), SMALL, INK2, 2);
            if n > 1 { ui.fill(rect(c.x, y - 10.0, w, 1.0), 0.0, WHITE.a(0.08)) }
            y += 80.0;
        }
    }
    let total = y + off + BAR + 40.0;
    ui.heights.insert(key.into(), total);
    ui.unclip();
    ui.scrollbar(key, scroll_track(ui, c), total);
}
fn scroll_track(ui: &Ui, c: &Ctx) -> Rect {
    rect(c.r.x, TOP - 14.0, c.r.w + 8.0, ui.h - TOP - BAR - 20.0)
}

/// Virtualized rows under a header drawn by the caller. Asks for more near the end.
fn rows(ui: &mut Ui, app: &App, l: &Local, tag: &str, f: &Feed<Track>, x: f32, y: f32, w: f32, ctx: Option<&str>, albums: bool, v: &View, out: &mut Out) {
    let first = ((-y) / ROW).floor().max(0.0) as usize;
    let last = (((ui.h - y) / ROW).ceil().max(0.0) as usize).min(f.items.len());
    for i in first..last {
        let t = &f.items[i];
        track_row(ui, app, l, tag, i, t, rect(x, y + i as f32 * ROW, w, ROW - 2.0), albums, || match v {
            View::Liked => Act::PlayLiked { genre: l.chips.on, first: Some(t.uri.clone()), mix: false },
            _ => Act::Play { tracks: f.items.clone(), at: i, context: ctx.map(str::to_string) },
        }, out);
    }
    if f.next.is_some() && last + 12 >= f.items.len() { out.push(Act::More(v.clone())) }
}

/// Where each genre chip goes, as (genre, x, line), and how many lines that takes. `MORE` is the
/// chip that shows the rest, or hides them again.
const MORE: usize = usize::MAX;
fn chip_lines(ui: &mut Ui, c: &Chips, w: f32) -> (Vec<(usize, f32, usize)>, usize) {
    const GAP: f32 = 8.0;
    let mut wide = |g: usize| if g == MORE { ui.chip_w(if c.all { "Less" } else { "More" }, false) } else { ui.chip_w(genre::NAMES[g], c.on == Some(g)) } + GAP;
    let whole: f32 = c.order.iter().map(|g| wide(*g)).sum();
    let mut show = c.order.clone();
    if whole > w + GAP {
        let room = w + GAP - wide(MORE);
        if !c.all {
            // One line: the most common, always with the one that is on.
            let mut used = c.on.map_or(0.0, &mut wide);
            show.retain(|g| c.on == Some(*g) || { used += wide(*g); used <= room });
        }
        show.push(MORE);
    }
    let (mut x, mut line) = (0.0, 0);
    let at = show.into_iter().map(|g| {
        let cw = wide(g);
        if x > 0.0 && x + cw > w + GAP { (x, line) = (0.0, line + 1) }
        x += cw;
        (g, x - cw, line)
    }).collect::<Vec<_>>();
    let lines = if at.is_empty() { 0 } else { line + 1 };
    (at, lines)
}

fn liked(ui: &mut Ui, app: &App, l: &mut Local, c: &Ctx, out: &mut Out) {
    let (title, all) = ("Liked Songs", &app.liked);
    l.chips.refresh(all, if app.demo() { crate::demo::genres } else { genre::of });
    let (chips, lines) = chip_lines(ui, &l.chips, c.w);
    let head = 128.0 + if lines > 0 { lines as f32 * 42.0 + 8.0 } else { 0.0 };
    let on = l.chips.on;
    let count = if on.is_some() { l.chips.shown.items.len() } else { all.items.len() };
    let total = TOP + head + count as f32 * ROW + BAR + 40.0;
    let off = ui.scroller(title, c.r, total);
    ui.push(c.r);
    let y = TOP - off;
    let mut pressed = None;
    for (g, x, line) in chips {
        let (name, label) = if g == MORE { ("genres".into(), if l.chips.all { "Less" } else { "More" }) } else { (format!("genre{g}"), genre::NAMES[g]) };
        if ui.chip(&name, label, c.x + x, y + 126.0 + line as f32 * 42.0, on == Some(g)).clicked { pressed = Some(g) }
    }
    ui.text(title, rect(c.x, y, c.w, 44.0), TITLE, INK);
    let songs = |n: usize| if n == 1 { "1 song".to_string() } else { format!("{n} songs") };
    let (known, sum) = (all.items.len(), all.total as usize);
    let mut again = false;
    let sub = match (&all.error, on) {
        (Some(e), Some(_)) => { again = true; format!("{} so far. {e}", songs(count)) }
        (None, Some(_)) if all.next.is_some() => format!("{} so far, checked {known} of {sum}", songs(count)),
        (None, Some(_)) => format!("{count} of {}", songs(sum)),
        (None, None) if all.loaded => songs(sum),
        _ => String::new(),
    };
    ui.text(&sub, rect(c.x + 1.0, y + 42.0, c.w, 22.0), BODY, INK2);
    if again {
        let x = c.x + ui.m.width(&sub, BODY) + 14.0;
        if link(ui, "likedretry", "Try again", x, y + 40.0, l.hue()) { out.push(Act::Retry(View::Liked)) }
    }
    let f = if on.is_some() { &l.chips.shown } else { all };
    if all.items.is_empty() {
        let (s, r) = feed_note(all, "Songs you like on Spotify show up here.");
        note(ui, &s, r, c.x, y + 76.0, c.w, &View::Liked, l.hue(), out);
    } else {
        let (p, w) = ui.pill("likedplay", "Play", Some('\u{F5B0}'), c.x, y + 72.0, true);
        if p.clicked && count > 0 { out.push(Act::PlayLiked { genre: on, first: None, mix: false }) }
        if ui.pill("likedshuffle", "Shuffle", Some('\u{E8B1}'), c.x + w + 10.0, y + 72.0, false).0.clicked && count > 0 {
            out.push(Act::PlayLiked { genre: on, first: None, mix: true });
        }
        rows(ui, app, l, "liked", f, c.x - 8.0, y + head, c.w + 8.0, None, true, &View::Liked, out);
        // A genre covers every liked song, so the ones not loaded yet are fetched, a page at a time.
        if on.is_some() && all.next.is_some() && all.error.is_none() && !all.busy { out.push(Act::More(View::Liked)) }
    }
    ui.unclip();
    ui.scrollbar(title, scroll_track(ui, c), total);
    match pressed {
        Some(MORE) => l.chips.all = !l.chips.all,
        Some(g) => l.chips.on = if on == Some(g) { None } else { Some(g) },
        None => {}
    }
}

fn shelf(ui: &mut Ui, app: &App, l: &Local, c: &Ctx, title: &str, f: &Feed<Card>, empty: &str, out: &mut Out) {
    let (n, cw) = columns(c.w + 20.0);
    let total = TOP + 64.0 + f.items.len().div_ceil(n) as f32 * (cw + CARD_EXTRA + 12.0) + BAR + 40.0;
    let off = ui.scroller(title, c.r, total);
    ui.push(c.r);
    let y = TOP - off;
    ui.text(title, rect(c.x, y, c.w, 44.0), TITLE, INK);
    if f.items.is_empty() {
        let (s, r) = feed_note(f, empty);
        note(ui, &s, r, c.x, y + 58.0, c.w, &app.view, l.hue(), out);
    }
    grid(ui, app, l, title, &f.items, c.x - 10.0, y + 58.0, c.w + 20.0, out);
    if f.next.is_some() && total - off < ui.h * 2.0 { out.push(Act::More(app.view.clone())) }
    ui.unclip();
    ui.scrollbar(title, scroll_track(ui, c), total);
}

fn detail(ui: &mut Ui, app: &App, l: &Local, c: &Ctx, k: Kind, did: &str, out: &mut Out) {
    let Some(d) = app.details.get(&(k, did.to_string())) else { return };
    let v = &app.view;
    let key = format!("d{did}");
    let hero = 236.0;
    let (n, cw) = columns(c.w + 20.0);
    let songs_h = d.tracks.items.len() as f32 * ROW;
    let more = if d.albums.items.is_empty() { 0.0 } else { 56.0 + d.albums.items.len().div_ceil(n) as f32 * (cw + CARD_EXTRA + 12.0) };
    let total = TOP + hero + songs_h + more + 60.0 + BAR + 40.0;
    let off = ui.scroller(&key, c.r, total);
    ui.push(c.r);
    let y = TOP - off;
    let uri = app.uri_of(k, did);
    if let Some(card) = &d.card {
        let art = rect(c.x, y, 204.0, 204.0);
        let rad = if k == Kind::Artist { 102.0 } else { 26.0 };
        for i in 0..5 {
            let g = 4.0 + i as f32 * 5.0;
            ui.fill(rect(art.x - g * 0.4, art.y + 8.0 - g * 0.1, art.w + g * 0.8, art.h + g), rad + g, Color(0.0, 0.0, 0.0, 0.055));
        }
        ui.image(&card.cover, 640, art, rad);
        ui.stroke(art.inset(0.5), rad - 0.5, WHITE.a(0.18), 1.0);
        let tx = art.right() + 28.0;
        let tw = c.x + c.w - tx;
        ui.text(match k { Kind::Album => "Album", Kind::Playlist => "Playlist", Kind::Artist => "Artist" }, rect(tx, y + 26.0, tw, 20.0), SMALL, INK2);
        let f = [font(44, 700), font(34, 700), font(26, 700)].into_iter().find(|f| ui.m.width(&card.name, *f) <= tw).unwrap_or(font(26, 700));
        ui.text(&card.name, rect(tx - 1.0, y + 46.0, tw, 56.0), f, INK);
        let count = d.tracks.total.max(card.total);
        let mins: u32 = d.tracks.items.iter().map(|t| t.ms / 1000).sum::<u32>() / 60;
        let mut sub = if k == Kind::Artist { String::new() } else { card.sub.clone() };
        if k != Kind::Artist && count > 0 {
            sub += &if count == 1 { "  ·  1 song".to_string() } else { format!("  ·  {count} songs") };
            if d.tracks.next.is_none() && mins > 0 { sub += &if mins >= 60 { format!(", {} h {} min", mins / 60, mins % 60) } else { format!(", {mins} min") } }
        }
        ui.text(&sub, rect(tx, y + 104.0, tw, 22.0), BODY, INK2);
        let live = app.context == uri && !uri.is_empty();
        let (p, w) = ui.pill("dplay", if live && app.playing { "Pause" } else { "Play" }, Some(if live && app.playing { '\u{F8AE}' } else { '\u{F5B0}' }), tx, y + 146.0, true);
        if p.clicked { out.push(if live { Act::Toggle } else { Act::PlayCard(card.clone()) }) }
        let mut px = tx + w + 10.0;
        let s = app.saved.get(&uri).copied();
        if let Some(on) = s {
            let label = match (k, on) { (Kind::Artist, true) => "Following", (Kind::Artist, false) => "Follow", (_, true) => "Saved", _ => "Save" };
            let (h, sw) = ui.pill("dsave", label, Some(if on { '\u{EB52}' } else { '\u{EB51}' }), tx + w + 10.0, y + 146.0, false);
            if h.clicked { out.push(Act::Heart(uri.clone(), None)) }
            px += sw + 10.0;
        }
        let on = app.pinned(k, did);
        if ui.pill("dpin", if on { "On Home" } else { "Pin to Home" }, Some(if on { '\u{E73E}' } else { '\u{E718}' }), px, y + 146.0, false).0.clicked { out.push(Act::Pin(k, did.into())) }
    }
    let ly = y + hero;
    let blocked = k == Kind::Playlist && d.card.as_ref().is_some_and(|c| !c.mine);
    if d.tracks.items.is_empty() && (k != Kind::Artist) {
        if blocked && (d.tracks.error.is_some() || d.tracks.loaded) {
            ui.para("Spotify only lets personal apps list playlists you own or collaborate on. You can still play this one; its songs appear as they play.", rect(c.x, ly, c.w.min(560.0), 60.0), BODY, INK2, 3);
        } else {
            let (s, r) = feed_note(&d.tracks, "Nothing here yet.");
            note(ui, &s, r, c.x, ly, c.w, v, l.hue(), out);
        }
    } else {
        let tag = format!("dt{did}");
        rows(ui, app, l, &tag, &d.tracks, c.x - 8.0, ly, c.w + 8.0, Some(&uri).filter(|u| !u.is_empty()).map(|s| s.as_str()), k != Kind::Album, v, out);
    }
    if k == Kind::Artist {
        let gy = ly + songs_h + if songs_h > 0.0 { 24.0 } else { 0.0 };
        if d.albums.items.is_empty() && d.tracks.items.is_empty() {
            let (s, r) = feed_note(&d.albums, "No releases found.");
            note(ui, &s, r, c.x, gy, c.w, v, l.hue(), out);
        } else if !d.albums.items.is_empty() {
            ui.text("Albums and singles", rect(c.x, gy, c.w, 30.0), HEAD, INK);
            grid(ui, app, l, "dalb", &d.albums.items, c.x - 10.0, gy + 42.0, c.w + 20.0, out);
            if d.albums.next.is_some() && total - off < ui.h * 1.6 { out.push(Act::More(v.clone())) }
        }
    }
    ui.unclip();
    ui.scrollbar(&key, scroll_track(ui, c), total);
}

fn results(ui: &mut Ui, app: &App, l: &Local, c: &Ctx, out: &mut Out) {
    let key = "results";
    let est = *ui.heights.get(key).unwrap_or(&1400.0);
    let off = ui.scroller(key, c.r, est);
    ui.push(c.r);
    let mut y = TOP - off;
    let q = app.query.trim();
    if q.is_empty() {
        ui.text("Search", rect(c.x, y, c.w, 44.0), TITLE, INK);
        ui.text("Type a song, album, artist or playlist.", rect(c.x, y + 52.0, c.w, 24.0), BODY, INK2);
    } else if let Some(e) = &app.search_error {
        note(ui, e, true, c.x, y, c.w, &View::Search, l.hue(), out);
    } else if let Some((_, f)) = &app.found {
        if f.tracks.is_empty() && f.albums.is_empty() && f.artists.is_empty() && f.playlists.is_empty() {
            ui.text(&format!("No results for “{q}”"), rect(c.x, y, c.w, 44.0), HEAD, INK);
            ui.text("Check the spelling or try fewer words.", rect(c.x, y + 42.0, c.w, 24.0), BODY, INK2);
        }
        if !f.tracks.is_empty() {
            ui.text("Songs", rect(c.x, y, c.w, 30.0), HEAD, INK);
            y += 40.0;
            for (i, t) in f.tracks.iter().enumerate() {
                let r = rect(c.x - 8.0, y + i as f32 * ROW, c.w + 8.0, ROW - 2.0);
                if ui.visible(r) { track_row(ui, app, l, "found", i, t, r, true, || Act::Play { tracks: f.tracks.clone(), at: i, context: None }, out) }
            }
            y += f.tracks.len() as f32 * ROW + 26.0;
        }
        for (name, cards) in [("Artists", &f.artists), ("Albums", &f.albums), ("Playlists", &f.playlists)] {
            if !cards.is_empty() {
                ui.text(name, rect(c.x, y, c.w, 30.0), HEAD, INK);
                y += 40.0 + grid(ui, app, l, name, cards, c.x - 10.0, y + 40.0, c.w + 20.0, out) + 16.0;
            }
        }
    } else {
        ui.text("Searching…", rect(c.x, y, c.w, 30.0), BODY, INK2);
    }
    let total = y + off + BAR + 40.0;
    ui.heights.insert(key.into(), total);
    ui.unclip();
    ui.scrollbar(key, scroll_track(ui, c), total);
}

fn settings(ui: &mut Ui, app: &App, l: &mut Local, c: &Ctx, out: &mut Out) {
    let key = "settings";
    let est = *ui.heights.get(key).unwrap_or(&1100.0);
    let off = ui.scroller(key, c.r, est);
    ui.push(c.r);
    let mut y = TOP - off;
    let w = c.w.min(680.0);
    let hue = l.hue();
    ui.text("Settings", rect(c.x, y, w, 44.0), TITLE, INK);
    y += 66.0;
    let line = |ui: &mut Ui, title: &str, about: &str, y: f32, room: f32| {
        ui.text(title, rect(c.x, y, w - room, 22.0), STRONG, INK);
        ui.para(about, rect(c.x, y + 22.0, w - room, 44.0), SMALL, INK2, 2);
    };

    if app.demo() {
        line(ui, "Demo mode", "Invented artists and generated music. Connect Spotify to see your own library.", y, 200.0);
        let pw = ui.m.width("Connect Spotify", STRONG) + 40.0;
        if ui.pill("leave", "Connect Spotify", None, c.x + w - pw, y, true).0.clicked { out.push(Act::SignOut) }
        y += 84.0;
    } else {
        // Playback on this PC
        let (dot, title, about): (Color, &str, String) = match &app.solo {
            Solo::Starting | Solo::Pair | Solo::Ready | Solo::Failed(_) if app.rekey => (AMBER, "Change the Soloist API key", "Music on this PC stops for a moment while Soloist restarts. The key goes straight to Soloist, and Dashify doesn't keep a copy.".into()),
            Solo::Off => (INK3, "Playing through other devices", "Dashify is a remote for whichever Spotify device you pick.".into()),
            Solo::Missing => (AMBER, "Soloist isn't set up", "Soloist is Spotify's official background player for personal apps. Download it, extract it, then choose soloist.exe here.".into()),
            Solo::Starting => (AMBER, "Starting Soloist…", "This takes a few seconds.".into()),
            Solo::Pair => (AMBER, "Link this PC once", "Your key is in place. Now open Spotify, here or on a phone on the same network, play any song and pick “Dashify” from its device list. After that it signs in by itself.".into()),
            Solo::Ready => (GREEN, "This PC is ready to play", if app.quality.is_empty() { "Soloist is running in the background.".into() } else { format!("Soloist is running in the background. Current quality: {}.", app.quality) }),
            Solo::Failed(e) if e == soloist::NO_KEY => (AMBER, "Soloist needs its API key", "Create a key on Spotify's Soloist page and paste it here. It goes straight to Soloist, and Dashify doesn't keep a copy.".into()),
            Solo::Failed(e) => (AMBER, "Soloist stopped", e.clone()),
        };
        ui.text("Playback on this PC", rect(c.x, y, w, 30.0), HEAD, INK);
        y += 40.0;
        ui.fill(rect(c.x + 1.0, y + 7.0, 9.0, 9.0), 4.5, dot);
        ui.text(title, rect(c.x + 20.0, y, w, 22.0), STRONG, INK);
        ui.para(&about, rect(c.x + 20.0, y + 24.0, w - 20.0, 44.0), BODY, INK2, 3);
        y += 78.0;
        let mut x = c.x + 20.0;
        let mut btn = |ui: &mut Ui, name: &str, label: &str, main: bool| { let (h, bw) = ui.pill(name, label, None, x, y, main); x += bw + 10.0; h.clicked };
        let keyless = matches!(&app.solo, Solo::Failed(e) if e == soloist::NO_KEY);
        let form = (app.rekey || app.rekey_busy || keyless) && !matches!(app.solo, Solo::Off | Solo::Missing);
        if !form { l.solo_key.clear() }
        match &app.solo {
            _ if form => {}
            Solo::Off => if btn(ui, "useon", "Play on this PC", true) { out.push(Act::UseSoloist(true)) },
            Solo::Missing => {
                if btn(ui, "sget", "Get Soloist", true) { out.push(Act::Url(soloist::DOWNLOAD.into())) }
                if btn(ui, "spick", "Choose soloist.exe", false) { out.push(Act::PickSoloist) }
            }
            Solo::Failed(_) => {
                if btn(ui, "sstart", "Start again", true) { out.push(Act::StartSoloist) }
                if btn(ui, "skey", "Change API key", false) { out.push(Act::AskSoloKey(true)); ui.focus = id("solokey", 0) }
                if btn(ui, "sget", "Update", false) { out.push(Act::Url(soloist::DOWNLOAD.into())) }
            }
            _ => {
                if app.solo == Solo::Pair && btn(ui, "sopen", "Open Spotify", true) { out.push(Act::Url("spotify:".into())) }
                if btn(ui, "skey", "Change API key", false) { out.push(Act::AskSoloKey(true)); ui.focus = id("solokey", 0) }
                if btn(ui, "useoff", "Only control other devices", false) { out.push(Act::UseSoloist(false)) }
            }
        }
        y += if form { solo_key_form(ui, app, l, c.x + 20.0, y, w - 20.0, out) + 22.0 } else { 72.0 };
    }

    ui.text("Claude", rect(c.x, y, w, 30.0), HEAD, INK);
    y += 42.0;
    if app.has_key() {
        line(ui, "API key", "Connected. The key is encrypted for this Windows account and only ever sent to Anthropic.", y, 170.0);
        let pw = ui.m.width("Remove key", STRONG) + 40.0;
        if ui.pill("claudeoff", "Remove key", None, c.x + w - pw, y, false).0.clicked { out.push(Act::ForgetKey) }
        y += 74.0;
    } else {
        ui.para("With your own Claude API key, Claude chooses songs for you every day. The key is encrypted for this Windows account and only ever sent to Anthropic.", rect(c.x, y, w, 44.0), BODY, INK2, 2);
        y += 54.0;
        y += key_form(ui, app, l, c.x, y, w, out) + 18.0;
    }
    let names: Vec<&str> = claude::MODELS.iter().map(|m| m.name).collect();
    let mw = names.iter().map(|s| ui.m.width(s, STRONG) + 34.0).sum::<f32>() + 8.0;
    line(ui, "Model", "Opus chooses best. Sonnet and Haiku cost less per set.", y, mw + 20.0);
    if let Some(i) = ui.segmented("claudemodel", c.x + w - mw, y, &names, app.cfg.model) { out.push(Act::ClaudeModel(i)) }
    y += 74.0;
    let sw = ["Every day", "When I ask"].iter().map(|s| ui.m.width(s, STRONG) + 34.0).sum::<f32>() + 8.0;
    line(ui, "New picks", "Every day means the first time you open Dashify that day.", y, sw + 20.0);
    if let Some(i) = ui.segmented("claudedaily", c.x + w - sw, y, &["Every day", "When I ask"], !app.cfg.daily as usize) { out.push(Act::Daily(i == 0)) }
    y += 88.0;

    ui.text("Look", rect(c.x, y, w, 30.0), HEAD, INK);
    y += 46.0;
    let seg = |ui: &mut Ui, name: &str, labels: &[&str], at: usize, y: f32| {
        let sw: f32 = labels.iter().map(|s| ui.m.width(s, STRONG) + 34.0).sum::<f32>() + 8.0;
        ui.segmented(name, c.x + w - sw, y, labels, at)
    };
    line(ui, "Background", "How much of the visualizer shows through while you browse.", y, 270.0);
    let at = if app.cfg.frost < 0.35 { 0 } else if app.cfg.frost < 0.75 { 1 } else { 2 };
    if let Some(i) = seg(ui, "frost", &["Clear", "Soft", "Frosted"], at, y) { out.push(Act::Frost([0.15, 0.55, 1.0][i])) }
    y += 74.0;
    line(ui, "Visualizer detail", "Full renders at every pixel. Light suits integrated graphics.", y, 280.0);
    if let Some(i) = seg(ui, "quality", &["Light", "Balanced", "Full"], app.cfg.quality, y) { out.push(Act::Quality(i)) }
    y += 74.0;
    line(ui, "Frame rate", "Nearest even step of your display's rate. Halves at rest, stops when still.", y, 280.0);
    let caps = [30, 60, 120, 0];
    if let Some(i) = seg(ui, "fps", &["30", "60", "120", "Display"], caps.iter().position(|f| *f == app.cfg.fps).unwrap_or(2), y) { out.push(Act::Fps(caps[i])) }
    y += 88.0;

    ui.text("Keys", rect(c.x, y, w, 30.0), HEAD, INK);
    y += 42.0;
    let keys = [("Space", "Play or pause"), ("Ctrl + ← →", "Previous or next song"), ("← →", "Skip 5 seconds"), ("Ctrl + ↑ ↓", "Volume"), ("/", "Search"), ("F", "Visualizer only"), ("F11", "Full screen"), ("V or 1–6", "Change visualizer"), ("Q", "Queue"), ("Esc", "Back out")];
    for (i, (k, what)) in keys.into_iter().enumerate() {
        let (col, row) = ((i / 5) as f32, (i % 5) as f32);
        let r = rect(c.x + col * (w / 2.0), y + row * 34.0, w / 2.0, 30.0);
        let kw = ui.m.width(k, SMALL) + 18.0;
        ui.fill(rect(r.x, r.y + 3.0, kw, 24.0), 8.0, WHITE.a(0.11));
        ui.text_in(k, rect(r.x, r.y + 3.0, kw, 24.0), SMALL, INK, Align::Center);
        ui.text(what, rect(r.x + 98.0, r.y, w / 2.0 - 100.0, 30.0), BODY, INK2);
    }
    y += 5.0 * 34.0 + 30.0;

    if let Account::In(p) = &app.account {
        ui.text("Account", rect(c.x, y, w, 30.0), HEAD, INK);
        y += 42.0;
        line(ui, if p.name.is_empty() { "Signed in" } else { &p.name }, "Your session is encrypted for this Windows account and never leaves this PC. Spotify asks you to sign in again every 180 days.", y, 160.0);
        let pw = ui.m.width("Sign out", STRONG) + 40.0;
        if ui.pill("signout", "Sign out", None, c.x + w - pw, y, false).0.clicked { out.push(Act::SignOut) }
        y += 86.0;
    }
    ui.para("Dashify is an unofficial personal project and is not made or endorsed by Spotify.", rect(c.x, y, w, 40.0), SMALL, INK3, 2);
    let _ = hue;
    y += 40.0;
    let total = y + off + BAR + 40.0;
    ui.heights.insert(key.into(), total);
    ui.unclip();
    ui.scrollbar(key, scroll_track(ui, c), total);
}

fn welcome(ui: &mut Ui, app: &App, l: &mut Local, out: &mut Out) {
    ui.layer = Layer::Chrome;
    let waiting = app.account == Account::Waiting;
    let t = ui.anim(id("steps", 0), (l.steps || waiting) as u32 as f32, 12.0, 0.8);
    let (w, h) = (lerp(460.0, 600.0, t), lerp(330.0, 520.0, t));
    let r = rect((ui.w - w) / 2.0, (ui.h - h) / 2.0, w, h);
    ui.pane(Pane { bevel: 30.0, depth: 46.0, frost: 0.62, shadow: 0.45, ..Default::default() }.add(r, 38.0));
    ui.hit(id("wbody", 0), r);
    ui.push(r);
    let hue = l.hue();
    if t < 0.5 {
        ui.alpha = 1.0 - t * 2.0;
        logo(ui, rect(r.x + 40.0, r.y + 40.0, 56.0, 56.0));
        ui.text("Dashify", rect(r.x + 39.0, r.y + 112.0, 380.0, 50.0), font(38, 700), INK);
        ui.para("Your Spotify library behind liquid glass, with the music moving the light.", rect(r.x + 40.0, r.y + 166.0, 380.0, 50.0), font(15, 400), INK2, 2);
        let (p, pw) = ui.pill("connect", "Connect Spotify", None, r.x + 40.0, r.y + 246.0, true);
        if p.clicked { l.steps = true }
        if ui.pill("look", "Look around first", None, r.x + 50.0 + pw, r.y + 246.0, false).0.clicked { out.push(Act::Demo) }
    } else {
        ui.alpha = t * 2.0 - 1.0;
        let (x, tw) = (r.x + 40.0, r.w - 80.0);
        ui.text("Connect Spotify", rect(x, r.y + 30.0, tw, 40.0), font(26, 700), INK);
        ui.para("Personal apps like this one sign in with your own free Client ID. You need Premium, and you only do this once.", rect(x, r.y + 72.0, tw, 44.0), BODY, INK2, 2);
        let step = |ui: &mut Ui, n: usize, y: f32, title: &str, about: &str| {
            let b = rect(x, y + 1.0, 26.0, 26.0);
            ui.fill(b, 13.0, WHITE.a(0.14));
            ui.text_in(&n.to_string(), b, STRONG, INK, Align::Center);
            ui.text(title, rect(x + 40.0, y, tw - 150.0, 26.0), STRONG, INK);
            ui.para(about, rect(x + 40.0, y + 26.0, tw - 170.0, 40.0), SMALL, INK2, 2);
        };
        let y = r.y + 134.0;
        step(ui, 1, y, "Create an app on Spotify's dashboard", "Any name works. Tick Web API when it asks which APIs you'll use.");
        let pw = ui.m.width("Open", STRONG) + 40.0;
        if ui.pill("dash", "Open", None, x + tw - pw, y + 2.0, false).0.clicked { out.push(Act::Url("https://developer.spotify.com/dashboard/create".into())) }
        step(ui, 2, y + 80.0, "Paste this as its Redirect URI", auth::REDIRECT);
        let pw = ui.m.width("Copy", STRONG) + 40.0;
        if ui.pill("copyuri", "Copy", None, x + tw - pw, y + 82.0, false).0.clicked { out.push(Act::Copy(auth::REDIRECT.into(), "Redirect URI copied")) }
        step(ui, 3, y + 150.0, "Paste the app's Client ID here", "");
        let f = rect(x + 40.0, y + 182.0, tw - 40.0, 44.0);
        ui.fill(f, 22.0, Color(0.0, 0.0, 0.0, 0.24));
        ui.stroke(f.inset(0.5), 21.5, WHITE.a(0.16), 1.0);
        let enter = ui.field("clientid", rect(f.x + 18.0, f.y + 4.0, f.w - 36.0, 36.0), &mut l.client_id, "32 letters and digits");
        let by = r.bottom() - 74.0;
        if let Some(e) = &app.sign_in_error { ui.para(e, rect(x + 40.0, y + 236.0, tw - 40.0, 40.0), SMALL, AMBER, 2) }
        if waiting {
            ui.text("Finish signing in on Spotify's page in your browser.", rect(x, by, tw - 120.0, 42.0), BODY, INK);
            let pw = ui.m.width("Cancel", STRONG) + 40.0;
            if ui.pill("cancel", "Cancel", None, x + tw - pw, by, false).0.clicked { out.push(Act::CancelSignIn) }
        } else {
            let (p, pw) = ui.pill("signin", "Sign in with Spotify", None, x, by, true);
            if p.clicked || enter { out.push(Act::SignIn(l.client_id.clone())) }
            if ui.pill("wback", "Back", None, x + pw + 10.0, by, false).0.clicked { l.steps = false }
        }
    }
    let _ = hue;
    ui.unclip();
    ui.alpha = 1.0;
}
