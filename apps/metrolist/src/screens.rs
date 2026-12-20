//! Metrolist uses the stock scroll container, title and rounded rows. Playback controls
//! sit on black because their RGB565 bitmaps have no alpha channel.

use crate::bitmaps;
use crate::model::*;
use cmf_wp2_app::{Bitmap, BitmapA};
use cmf_wp2_app::lv::*;
use cmf_wp2_app::stock::{self, CIRCLE, GREY, ROW_BG, ROW_W, SCREEN, WHITE};

/// Font slots besides the system font (slot 0).
pub const F24: u8 = 1;
/// The heavier face of the headings: the stock set has no bold, and this is its heaviest text face.
pub const F36: u8 = 2;
/// The seek overlay's clock face.
pub const F48: u8 = 3;
/// Bytes one widget group can take: flush first when fewer are left.
const GROUP: usize = 620;
/// `Event.y` of an LVGL CLICKED event.
pub const CLICKED: i16 = 7;
/// `Event.y` of an LVGL VALUE_CHANGED event (a slider's or a switch's new value is in `delta`).
pub const VALUE_CHANGED: i16 = 28;
/// The search keyboard's most keys: 26 letters, space, DEL and Search.
pub const KEY_MAX: usize = 32;
/// Key codes that are not a letter: the letter keys carry `0..=25`.
pub const KEY_SPACE: u8 = 26;
pub const KEY_DEL: u8 = 27;
pub const KEY_GO: u8 = 28;

/// A row's text starts clear of the curved left edge; no icon or art circle sits behind it.
const TEXT_X: i16 = 28;
const TEXT_W: i32 = 360 - 2 * TEXT_X as i32;

// Player coordinates are offsets from the centre of the 466 px dial.
const DISC: i32 = 126;
const DISC_Y: i16 = -19;
const SIDE: i32 = 104;
const SIDE_X: i16 = 142;
const BOTTOM_Y: i16 = 146;
const TITLE_Y: i16 = -148;
const TITLE_H: i32 = 52;
const ARTIST_Y: i16 = -114;
const ARTIST_H: i32 = 32;
const PILL_3X: i16 = 100;

// The Disc player's own layout, measured off the reference (a 466 px face): a big play disc with a clear gap to the
// radial progress ring around it, the skips beside it, and the two pill-shaped controls low on the face.
const D_DISC: i32 = 128;
const D_RING: i32 = 162;
const D_RING_W: i32 = 5;
const D_DISC_Y: i16 = -10;
const D_SIDE: i32 = 92;
const D_SIDE_X: i16 = 158;
const D_BOTTOM_Y: i16 = 146;
const D_TITLE_Y: i16 = -170;
const D_ARTIST_Y: i16 = -134;
const D_PILL_X: i16 = 60;
const D_PILL_W: i32 = 96;
const D_PILL_H: i32 = 76;

/// Wire volume is a percentage. A crown step moves five percent.
pub const VOL_STEPS: i32 = 100;
pub const VOL_MSG: &str = "Media volume";

// The search screen: the query box under the Back button, then the keyboard down to the bottom edge: three QWERTY rows
// and a bottom row of DEL, space and Search. The key rows are as wide as the round face allows at their height: the
// top row spans 456 px where the chord is 464, the bottom row 228 where it is 266.
const SEARCH_BOX_Y: i16 = -95;
const SEARCH_BOX_W: i32 = 326;
const SEARCH_BOX_H: i32 = 64;
const SEARCH_BOX_R: i32 = 32;
const QUERY_HINT: &str = "Type a song";
const SEARCH_KEY_W: i32 = 40;
const SEARCH_KEY_H: i32 = 54;
const SEARCH_KEY_GAP: i16 = 4;
/// The keyboard's four rows, as offsets from the screen's centre: the last one ends 42 px above the bottom edge.
const KEY_Y: [i16; 4] = [-26, 32, 90, 148];

/// The Back button: a small round icon button in the top-left corner, inside the round face.
const BACK_SIZE: i32 = 56;
const BACK_X: i16 = 88;
const BACK_Y: i16 = 55;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Home,
    Style,
    Colors,
    Equalizer,
    Controller,
    Queue,
    Volume,
    Browse,
    List,
    Search,
    Devices,
}

/// What the app reacts to on the current screen; unused handles are `ROOT` (never an event target).
#[derive(Clone, Copy)]
pub struct Screen {
    pub kind: Kind,
    pub page: Obj,
    pub rows: [Obj; MAX_ITEMS],
    /// For a list row: the folder's node id, `NONE` for a song.
    pub row_ids: [u8; MAX_ITEMS],
    pub row_count: u8,
    pub title: Obj,
    /// The title's marquee, shown instead of `title` when the text is wider than its box.
    pub title_roll: Obj,
    pub title_width: i32,
    title_window: Obj,
    pub values: [Obj; 5],
    thumbnail: [Obj; 7],
    pub mode: u8,
    show_art: bool,
    palette_seed: u16,
    pub artist: Obj,
    pub progress: Obj,
    rail: Obj,
    bands: [Obj; BANDS],
    elapsed: Obj,
    total: Obj,
    pub prev: Obj,
    pub play: Obj,
    pub next: Obj,
    /// The player's two bottom pills: the sound settings and the "Play on" outputs. The volume is the crown.
    pub vol: Obj,
    pub queue_btn: Obj,
    /// The play button's progress circle (`ROOT` for a theme without one, or when the loader has no arc).
    pub ring: Obj,
    /// The Disc player's uncompleted track ring: its own arc, so both bands share a centreline.
    ring_track: Obj,
    /// The fallback colour the player was built with (0 when the accent decides).
    primary: i32,
    /// The seek overlay (built hidden on every player): the big ring and the two time labels.
    pub seek_ring: Obj,
    pub seek_time: Obj,
    pub seek_total: Obj,
    /// The player's Output pill: it opens the "Play on" page.
    pub out_btn: Obj,
    /// The queue screen's fixed Back pill (`ROOT` elsewhere): it only goes back.
    pub back_btn: Obj,
    /// The play button's two icons (bitmaps): one flag record each, so the two can never be left showing at once.
    pub pause_icon: Obj,
    pub play_icon: Obj,
    pub hint: Obj,
    /// A fixed status bar at the bottom of a song list (`ROOT` when the screen has none).
    pub status: Obj,
    /// The queue screen's rows, in queue order.
    pub queue_rows: [Obj; MAX_ITEMS],
    queue_artists: [Obj; MAX_ITEMS],
    pub queue_count: u8,
    /// The volume screen's slider (`ROOT` elsewhere): the app's track over the phone's volume keys.
    pub volume: Obj,
    /// The search screen's keyboard: one handle per key, with its code (a letter's index, or `KEY_SPACE` /
    /// `KEY_DEL` / `KEY_GO`).
    pub keys: [Obj; KEY_MAX],
    pub key_codes: [u8; KEY_MAX],
    pub key_count: u8,
    /// The box that shows what has been typed (and its hint while it is empty).
    pub query: Obj,
}

const EMPTY: Screen = Screen {
    kind: Kind::Home,
    page: ROOT,
    rows: [ROOT; MAX_ITEMS],
    row_ids: [NONE; MAX_ITEMS],
    row_count: 0,
    title: ROOT,
    title_roll: ROOT,
    title_width: TITLE_BOX,
    title_window: ROOT,
    values: [ROOT; 5],
    thumbnail: [ROOT; 7],
    mode: 0,
    show_art: false,
    palette_seed: 0,
    artist: ROOT,
    progress: ROOT,
    rail: ROOT,
    bands: [ROOT; BANDS],
    elapsed: ROOT,
    total: ROOT,
    prev: ROOT,
    play: ROOT,
    next: ROOT,
    vol: ROOT,
    queue_btn: ROOT,
    ring: ROOT,
    ring_track: ROOT,
    primary: 0,
    seek_ring: ROOT,
    seek_time: ROOT,
    seek_total: ROOT,
    out_btn: ROOT,
    back_btn: ROOT,
    pause_icon: ROOT,
    play_icon: ROOT,
    hint: ROOT,
    status: ROOT,
    queue_rows: [ROOT; MAX_ITEMS],
    queue_artists: [ROOT; MAX_ITEMS],
    queue_count: 0,
    volume: ROOT,
    keys: [ROOT; KEY_MAX],
    key_codes: [0; KEY_MAX],
    key_count: 0,
    query: ROOT,
};

impl Screen {
    pub const fn empty() -> Screen {
        EMPTY
    }
}

type Flush<'a> = &'a mut dyn FnMut(&mut Batch) -> Result<(), LvError>;

fn room(b: &mut Batch, flush: Flush) -> Result<(), LvError> {
    if b.bytes().len() + GROUP > BUF {
        flush(b)
    } else {
        Ok(())
    }
}

/// The fonts, in a batch of their own.
pub fn fonts(b: &mut Batch) -> Result<(), LvError> {
    stock::font(b)?;
    b.font(F24, StockFont::F24M)?;
    b.font(F36, StockFont::F36M)?;
    b.font(F48, StockFont::F48M)
}

/// Once, first: the system font and white text for everything.
// The app has one UI thread. Keep the current Material roles available to
// screens built after a track change, without storing a palette per widget.
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
static COLORS: AtomicU32 = AtomicU32::new(stock::ACCENT as u32);
static CARD: AtomicU32 = AtomicU32::new(ROW_BG as u32);
fn card_fill() -> i32 {
    CARD.load(Relaxed) as i32
}
fn muted() -> i32 {
    if card_fill() == ROW_BG {
        GREY
    } else {
        mix(card_fill() as u16, foreground() as u16, 22) as i32
    }
}
static INK: AtomicU32 = AtomicU32::new(0xffff_ffff);
// Dark TONAL_SPOT, contrast 0, from Metrolist themeColorScheme.
// seed, primary, surfaceContainer, onPrimary, secondaryContainer,
// onSecondaryContainer and onSurface, packed as RGB565.
const SWATCHES: [[u16; 7]; 11] = [
    [0xfb2e, 0xfdb7, 0x20a2, 0x6186, 0x51a6, 0xddb6, 0xff1c],
    [0xfc48, 0xf5d3, 0x20a2, 0x59a3, 0x49a4, 0xddb4, 0xff1a],
    [0xfe48, 0xe610, 0x18c2, 0x51e1, 0x41c3, 0xd5f3, 0xf73a],
    [0x9eca, 0xbe73, 0x10c2, 0x3224, 0x31e5, 0xbe14, 0xe73a],
    [0x46b4, 0xa697, 0x10c2, 0x1a46, 0x2a06, 0xae36, 0xdf5c],
    [0x4e7d, 0x9e7b, 0x10c3, 0x122a, 0x29e8, 0xae19, 0xdf3d],
    [0x6cdf, 0xb63d, 0x10c3, 0x320c, 0x31c9, 0xbdfa, 0xe73e],
    [0xb4bf, 0xce1d, 0x18c3, 0x41cb, 0x39c9, 0xc5da, 0xef1d],
    [0xfc19, 0xedda, 0x18a3, 0x59a9, 0x49a8, 0xd5b8, 0xf71d],
    [0xd0c4, 0xfdb5, 0x20a2, 0x6185, 0x51a6, 0xddb6, 0xff1b],
    // Keep White neutral instead of applying the default cyan hue of an achromatic seed.
    [0xffff, 0xffff, 0x10a2, 0x0000, 0x39c7, 0xd69a, 0xef7d],
];
pub fn valid_source(id: u8) -> u8 {
    if usize::from(id) <= SWATCHES.len() {
        id
    } else {
        0
    }
}

pub fn apply_colors(layout: Layout, player: bool, primary: u16, roles: [u16; 5]) {
    if player {
        if layout.theme == 1 {
            // Soft Focus uses white controls over the cover, independent of both palettes.
            set_colors(0, [0; 5]);
        } else {
            set_colors(primary, roles);
        }
        return;
    }
    let mut raw = primary;
    if layout.source != 0 {
        let [seed, accent, bg, ink, card, detail, text] = SWATCHES[usize::from(layout.source) - 1];
        raw = seed;
        set_colors(accent, [bg, ink, card, detail, text]);
    } else {
        set_colors(primary, roles);
    }
    if !layout.app_colors {
        set_colors(0, [0; 5]);
        if raw != 0 {
            COLORS.store(raw as u32, Relaxed);
            INK.store(if raw == 0xd0c4 { 0xffff_ffff } else { 0xffff }, Relaxed);
        }
    }
}
pub fn set_colors(primary: u16, roles: [u16; 5]) {
    if primary == 0 || roles[4] == 0 {
        CARD.store(ROW_BG as u32, Relaxed);
        COLORS.store(stock::ACCENT as u32, Relaxed);
        INK.store(0xffff_ffff, Relaxed);
    } else {
        CARD.store(mix(roles[0], roles[2], 19) as u32, Relaxed);
        COLORS.store(primary as u32 | ((roles[0] as u32) << 16), Relaxed);
        INK.store(roles[4] as u32 | ((roles[1] as u32) << 16), Relaxed);
    }
}
fn surface() -> i32 {
    (COLORS.load(Relaxed) >> 16) as i32
}
fn highlight() -> i32 {
    (COLORS.load(Relaxed) & 65535) as i32
}
pub fn foreground() -> i32 {
    (INK.load(Relaxed) & 65535) as i32
}
fn on_highlight() -> i32 {
    (INK.load(Relaxed) >> 16) as i32
}

pub fn theme(b: &mut Batch) -> Result<(), LvError> {
    stock::theme(b)?;
    b.style(ROOT, Prop::TextColor, 0, foreground())
}

/// Deletes the current screen (its page, with every object and its scroll bar, and the fixed Back pill).
pub fn leave(b: &mut Batch, s: &Screen) -> Result<(), LvError> {
    if s.page != ROOT {
        b.del(s.page)?;
    }
    // Home owns both header buttons through its scrolling page.
    let back = if s.kind == Kind::Home { ROOT } else { s.back_btn };
    for o in [s.status, back] {
        if o != ROOT {
            let _ = b.del(o);
        }
    }
    Ok(())
}

fn list_page(b: &mut Batch) -> Result<Obj, LvError> {
    let (page, _) = stock::page(b)?;
    opaque(b, page)?;
    b.style(page, Prop::PadBottom, 0, 112)?;
    // The loader resizes each card around a fixed 16 px origin.
    b.style(page, Prop::PadLeft, 0, (SCREEN - ROW_W) / 2)?;
    b.flex(
        page,
        Flow::Column,
        FlexAlign::Start,
        FlexAlign::Start,
        FlexAlign::Start,
    )?;
    b.focus(page, FOCUS_CARDS)?;
    Ok(page)
}

fn heading(b: &mut Batch, flush: Flush, page: Obj, text: &str) -> Result<Obj, LvError> {
    room(b, flush)?;
    let t = stock::title(b, page, text)?;
    b.style(t, Prop::TextColor, 0, highlight())?;
    b.size(t, 360, 68)?;
    b.style(t, Prop::PadTop, 0, 11)?;
    // Only the song list has a variable title. Its header has no side buttons.
    if text.len() > 9 {
        b.style(t, Prop::PadLeft, 0, 28)?;
        b.style(t, Prop::PadRight, 0, 28)?;
    }
    b.long_mode(t, LongMode::Scroll)?;
    b.style(t, Prop::TextFont, 0, F36 as i32)?;
    Ok(t)
}

// Store coverage only. Each screen uses disjoint slices of one RGB565
// scratch buffer, reused only after the old LVGL page has been deleted.
// The player is the largest user: 576 px for the play glyph, then four
// 26x26 control glyphs (the skips and the two pills).
const IMAGE_AREA: usize = 4032;
struct Mask {
    w: u16,
    start: usize,
    alpha: &'static [u8],
}
const fn mask<const N: usize>(src: &[u16], orange: bool) -> [u8; N] {
    let mut a = [0; N];
    let mut i = 0;
    while i < N {
        a[i] = if orange {
            (((src[i] >> 11) * 32 + 15) / 31) as u8
        } else {
            ((((src[i] >> 5) & 63).saturating_sub(11) * 32 + 26) / 52) as u8
        };
        i += 1;
    }
    a
}
fn image_area(start: usize, n: usize) -> &'static mut [u16] {
    #[cfg(not(test))]
    unsafe {
        static mut BUFFER: [u16; IMAGE_AREA] = [0; IMAGE_AREA];
        assert!(start + n <= IMAGE_AREA);
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(BUFFER).cast::<u16>().add(start), n)
    }
    #[cfg(test)]
    {
        assert!(start + n <= IMAGE_AREA);
        std::boxed::Box::leak(std::vec![0u16;n].into_boxed_slice())
    }
}
fn icon(
    b: &mut Batch,
    flush: Flush,
    parent: Obj,
    bm: &Mask,
    x: i16,
    y: i16,
) -> Result<Obj, LvError> {
    room(b, flush)?;
    let img = b.image(parent)?;
    let px = image_area(bm.start, bm.alpha.len());
    let (bg, fg) = if bm.alpha.len() > 800 {
        (surface(), highlight())
    } else {
        (card_fill(), foreground())
    };
    for (dst, alpha) in px.iter_mut().zip(bm.alpha) {
        *dst = mix(bg as u16, fg as u16, *alpha as u32);
    }
    b.set_image(img, px, bm.w, (px.len() / bm.w as usize) as u16)?;
    b.align(img, Align::Center, x, y)?;
    b.flags(img, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(img)
}

// Composite the monochrome RGB565 assets onto the actual button material at build time.
const fn matte<const N: usize>(src: &Bitmap, width: usize, bg: u16, fg: u16) -> [u16; N] {
    let height = N / width;
    let mut p = [0; N];
    let mut i = 0;
    while i < N {
        // Sample volume icons at their display size at compile time.
        let x = (i % width * 2 + 1) * src.w as usize / (width * 2);
        let y = (i / width * 2 + 1) * src.h as usize / (height * 2);
        let alpha = ((src.px[y * src.w as usize + x] >> 5) & 63) as u32;
        let mut shift = 0;
        while shift < 16 {
            let mask = if shift == 5 { 63 } else { 31 };
            let a = ((bg >> shift) & mask) as u32;
            let b = ((fg >> shift) & mask) as u32;
            p[i] |= (((a * (63 - alpha) + b * alpha + 31) / 63) as u16) << shift;
            shift += if shift == 5 { 6 } else { 5 };
        }
        i += 1;
    }
    p
}

// Widths in sixteenths of a pixel from Metrolist Rounded.PlayArrow.
// Mirror the top half and composite the edge against the actual play disc.
fn play_image(b: &mut Batch, parent: Obj, bg: i32, fg: i32) -> Result<Obj, LvError> {
    const WIDTH: [u16; 28] = [
        50, 107, 145, 176, 203, 230, 254, 280, 305, 331, 356, 380, 406, 431, 456, 481, 507, 532,
        557, 582, 608, 633, 658, 683, 705, 720, 727, 731,
    ];
    let px = image_area(0, 46 * 56);
    for (y, row) in px.chunks_exact_mut(46).enumerate() {
        let k = y.min(55 - y);
        let left = [44, 20, 8, 2].get(k).copied().unwrap_or(0i32);
        let right = left + WIDTH[k] as i32;
        for (x, v) in row.iter_mut().enumerate() {
            let x = x as i32 * 16;
            let a = ((x + 16).min(right) - x.max(left)).max(0);
            let blend = |mask| (((bg & mask) * (16 - a) + (fg & mask) * a) >> 4) & mask;
            *v = (blend(0xf81f) | blend(0x07e0)) as u16;
        }
    }
    let o = b.image(parent)?;
    b.set_image(o, px, 46, 56)?;
    b.align(o, Align::Center, 4, 0)?;
    b.flags(o, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(o)
}
// Small solid glyphs use native objects. RGB565 images would expose their
// rectangular matte on the translucent controls (and the loader keeps only 8
// images per page, which the artwork's strips already use most of).
fn action(
    b: &mut Batch,
    flush: Flush,
    parent: Obj,
    x: i16,
    y: i16,
    kind: u8,
    (fill, ink, themed): (i32, i32, bool),
) -> Result<Obj, LvError> {
    room(b, flush)?;
    let opacity = if !themed {
        38
    } else if kind == 0 {
        204
    } else if kind == 1 {
        217
    } else {
        128
    };
    let btn = round_btn(
        b,
        parent,
        if kind < 2 { SIDE } else { 84 },
        x,
        y,
        fill,
        opacity,
    )?;
    b.style(btn, Prop::BgOpa, stock::PRESSED, 90)?;
    let mut stroke = |x: i16, y: i16, w: i32, h: i32, r: i32| -> Result<(), LvError> {
        room(b, flush)?;
        let o = b.create(Class::Obj, btn)?;
        b.size(o, w, h)?;
        b.align(o, Align::Center, x, y)?;
        b.style(o, Prop::BorderWidth, 0, 0)?;
        b.style(o, Prop::Radius, 0, r)?;
        b.style(o, Prop::BgColor, 0, ink)?;
        b.style(o, Prop::BgOpa, 0, 255)?;
        b.flags(o, &[], &[Flag::Clickable, Flag::Scrollable])
    };
    match kind {
        // The skips: a bar and a triangle, the triangle facing the way the song moves.
        0 | 1 => {
            let dir = if kind == 0 { -1 } else { 1 };
            stroke(16 * dir, 0, 6, 38, 3)?;
            for i in 0..14 {
                stroke(
                    (i * 2 - 16) * dir,
                    0,
                    2,
                    36 - i as i32 * 2 - ((i as i32 * 2) / 3),
                    0,
                )?;
            }
        }
        // The queue's dots: three lines, the last short.
        2 => {
            for y in [-12, -2, 8] {
                stroke(-7, y, 23, 4, 2)?;
            }
            stroke(12, 0, 4, 24, 2)?;
            stroke(15, -10, 8, 4, 2)?;
            stroke(7, 10, 13, 10, 5)?;
        }
        // The sound: a speaker box, a stepped cone and two waves.
        4 => {
            stroke(-13, 0, 8, 14, 2)?;
            for i in 0..6 {
                stroke(-9 + 2 * i, 0, 2, 16 + i as i32 * 3, 0)?;
            }
            for (x, y) in [(7, 6), (9, 4), (10, 0), (15, 12), (17, 9), (19, 5), (20, 0)] {
                stroke(x, y, 4, 6, 2)?;
                if y > 0 {
                    stroke(x, -y, 4, 6, 2)?;
                }
            }
        }
        // The outputs: a phone with a watch beside it.
        _ => {
            stroke(0, -13, 36, 4, 2)?;
            for side in [-1, 1] {
                stroke(16 * side, -2, 4, 24, 1)?;
                stroke(13 * side, 9, 10, 4, 1)?;
            }
            for i in 0..6 {
                stroke(0, 5 + i * 2, 4 + i as i32 * 4, 2, 0)?;
            }
        }
    }
    Ok(btn)
}

fn icon_pill(
    b: &mut Batch,
    flush: Flush,
    parent: Obj,
    x: i16,
    y: i16,
    bm: &Mask,
) -> Result<Obj, LvError> {
    room(b, flush)?;
    let btn = round_btn(b, parent, 84, x, y, card_fill(), 255)?;
    icon(b, flush, btn, bm, 0, 0)?;
    Ok(btn)
}

// Four-by-four coverage at compile time keeps the chevron smooth without
// extra image storage or work on the watch. Coordinates use eighth pixels.
const fn back_pixel(x: i32, y: i32) -> u16 {
    let mut n = 0;
    let mut i = 0;
    while i < 16 {
        let dx = x * 8 + 2 * (i % 4) + 1 - 57;
        let dy = (y * 8 + 2 * (i / 4) + 1 - 96).abs();
        let along = (dx + dy) / 2;
        let t = if along < 0 {
            0
        } else if along > 74 {
            74
        } else {
            along
        };
        if (dx - t) * (dx - t) + (dy - t) * (dy - t) <= 169 {
            n += 1;
        }
        i += 1;
    }
    let bg = ROW_BG as u16;
    let rb = (bg as u32 & 0xf81f) * (16 - n) + 0xf81f * n;
    let g = (bg as u32 & 0x07e0) * (16 - n) + 0x07e0 * n;
    (((rb >> 4) & 0xf81f) | ((g >> 4) & 0x07e0)) as u16
}

const fn glyph(kind: u8) -> [u16; 24 * 24] {
    let mut pixels = [ROW_BG as u16; 24 * 24];
    let mut i = 0;
    while i < pixels.len() {
        let x = (i % 24) as i32;
        let y = (i / 24) as i32;
        let ink = match kind {
            0 => {
                pixels[i] = back_pixel(x, y);
                false
            }
            _ => {
                (x >= 2 && x <= 3 && y >= 4 && y <= 19)
                    || (x >= 6 && x <= 21 && y >= 10 && y <= 13 && (y == 10 || y == 13 || x >= 19))
            }
        };
        if ink {
            pixels[i] = WHITE as u16;
        }
        i += 1;
    }
    pixels
}

static GLYPHS: [[u8; 576]; 2] = [mask(&glyph(0), false), mask(&glyph(4), false)];
fn symbol(b: &mut Batch, flush: Flush, parent: Obj, id: usize, x: i16) -> Result<(), LvError> {
    let index = if id == 0 { 0 } else { 1 };
    icon(
        b,
        flush,
        parent,
        &Mask {
            w: 24,
            start: index * 576,
            alpha: &GLYPHS[index],
        },
        x,
        0,
    )?;
    Ok(())
}

fn back_button(b: &mut Batch, flush: Flush) -> Result<Obj, LvError> {
    let btn = b.create(Class::Btn, ROOT)?;
    b.size(btn, BACK_SIZE, BACK_SIZE)?;
    b.align(btn, Align::TopLeft, BACK_X, BACK_Y)?;
    b.style(btn, Prop::Radius, 0, CIRCLE)?;
    b.style(btn, Prop::BgColor, 0, card_fill())?;
    b.style(btn, Prop::BgOpa, 0, 255)?;
    b.style(btn, Prop::BgColor, stock::PRESSED, foreground())?;
    b.style(btn, Prop::BgOpa, stock::PRESSED, 40)?;
    b.style(btn, Prop::BorderWidth, 0, 0)?;
    b.events(btn, &[Ev::Clicked])?;
    symbol(b, flush, btn, 0, 0)?;
    Ok(btn)
}

fn list_fill(b: &mut Batch, row: Obj, selected: bool) -> Result<(), LvError> {
    let (base, tint) = if selected {
        (highlight(), on_highlight())
    } else {
        (card_fill(), foreground())
    };
    b.style(row, Prop::BgColor, 0, base)?;
    b.style(
        row,
        Prop::BgColor,
        stock::PRESSED,
        mix(base as u16, tint as u16, 6) as i32,
    )
}

fn focus_row(
    b: &mut Batch,
    flush: Flush,
    page: Obj,
    name: &str,
    detail: &str,
) -> Result<(Obj, Obj), LvError> {
    room(b, flush)?;
    let row = stock::focus_card(b, page, 96)?;
    list_fill(b, row, false)?;
    b.size(row, 360, 96)?;
    b.style(row, Prop::Radius, 0, 48)?;
    row_labels(b, row, name, detail, TEXT_X).map(|artist| (row, artist))
}

fn row_labels(b: &mut Batch, row: Obj, name: &str, detail: &str, x: i16) -> Result<Obj, LvError> {
    let width = TEXT_W - i32::from(x - TEXT_X);
    let t = b.create(Class::Label, row)?;
    b.size(t, width, if detail.is_empty() { 44 } else { 40 })?;
    b.long_mode(t, LongMode::Dot)?;
    b.text(t, name)?;
    b.align(
        t,
        Align::LeftMid,
        x,
        if detail.is_empty() { 6 } else { -12 },
    )?;
    b.flags(t, &[], &[Flag::Clickable, Flag::Scrollable])?;
    let mut artist = ROOT;
    if !detail.is_empty() {
        let d = b.create(Class::Label, row)?;
        b.size(d, width, 30)?;
        b.long_mode(d, LongMode::Dot)?;
        b.style(d, Prop::TextFont, 0, F24 as i32)?;
        b.style(d, Prop::TextColor, 0, muted())?;
        b.text(d, detail)?;
        b.align(d, Align::LeftMid, x, 23)?;
        b.flags(d, &[], &[Flag::Clickable, Flag::Scrollable])?;
        artist = d;
    }
    Ok(artist)
}

pub fn home(b: &mut Batch, flush: Flush) -> Result<Screen, LvError> {
    room(b, flush)?;
    // Focus uses the viewport midpoint. Keep the full dial for the curved
    // scrollbar and include the header in the first row's leading space.
    const ROW: i32 = 96;
    const HEADER: i32 = 128;
    const EDGE: i32 = (SCREEN - ROW) / 2;
    let page = list_page(b)?;
    b.style(page, Prop::PadTop, 0, EDGE - HEADER - stock::ROW_GAP)?;
    b.style(page, Prop::PadBottom, 0, EDGE)?;
    room(b, flush)?;
    let header = stock::card(b, page, HEADER)?;
    b.style(header, Prop::BgOpa, 0, 0)?;
    b.flags(header, &[], &[Flag::Clickable, Flag::Scrollable])?;
    centred(b, header, -8, 180, 46, "Metrolist", highlight(), Some(F36))?;
    let back = round_btn(b, header, BACK_SIZE, -117, -15, card_fill(), 255)?;
    symbol(b, flush, back, 0, 0)?;
    room(b, flush)?;
    let style = round_btn(b, header, BACK_SIZE, 117, -15, card_fill(), 255)?;
    // The accent dot that marks the appearance settings (the palette bitmap was the largest asset; a native
    // circle keeps the button without its 2.3 KiB rodata).
    room(b, flush)?;
    let dot = b.create(Class::Obj, style)?;
    b.size(dot, 22, 22)?;
    b.align(dot, Align::Center, 0, 0)?;
    b.style(dot, Prop::Radius, 0, CIRCLE)?;
    b.style(dot, Prop::BgColor, 0, WHITE as i32)?;
    b.style(dot, Prop::BgOpa, 0, 255)?;
    b.style(dot, Prop::BorderWidth, 0, 0)?;
    b.flags(dot, &[], &[Flag::Clickable, Flag::Scrollable])?;
    let mut s = Screen {
        kind: Kind::Home,
        page,
        back_btn: back,
        ..EMPTY
    };
    let entries = [
        ("Now playing", "Playback and queue"),
        ("Search", "Find a song"),
        ("Library", "Playlists and albums"),
    ];
    // The same rows the Library lists: full-width rounded cards, name and detail at the text edge.
    for (i, (name, detail)) in entries.into_iter().enumerate() {
        s.rows[i] = focus_row(b, flush, page, name, detail)?.0;
        s.row_count += 1;
    }
    // The stock clock is drawn above the app. Mask only its top cap,
    // leaving the curved scroll indicator and the header controls clear.
    let cap = b.create(Class::Obj, ROOT)?;
    b.size(cap, 280, 34)?;
    b.align(cap, Align::TopMid, 0, 0)?;
    b.style(cap, Prop::Radius, 0, 0)?;
    b.style(cap, Prop::BorderWidth, 0, 0)?;
    opaque(b, cap)?;
    b.flags(cap, &[], &[Flag::Clickable, Flag::Scrollable])?;
    s.status = cap;
    s.rows[3] = style;
    s.row_count = 4;
    Ok(s)
}

/// The root categories the phone sent.
pub fn browse(b: &mut Batch, flush: Flush, m: &Model) -> Result<Screen, LvError> {
    if m.root_count == 0 {
        return empty_view(
            b,
            flush,
            Kind::Browse,
            "Library",
            "No categories yet",
            false,
            true,
        );
    }
    room(b, flush)?;
    let page = list_page(b)?;
    let mut s = Screen {
        kind: Kind::Browse,
        page,
        ..EMPTY
    };
    s.title = heading(b, flush, page, "Library")?;
    for (i, cat) in m.root.iter().enumerate().take(m.root_count as usize) {
        s.rows[i] = focus_row(
            b,
            flush,
            page,
            cat.label(),
            if cat.is_folder() { "" } else { "Songs" },
        )?
        .0;
        s.row_count = (i + 1) as u8;
    }
    Ok(s)
}

/// The open node: folders, or songs that start a queue.
pub fn list(b: &mut Batch, flush: Flush, m: &Model) -> Result<Screen, LvError> {
    if !m.list_ready || m.item_count == 0 {
        let text = if !m.list_ready {
            "Loading songs..."
        } else {
            match m.list_code {
                1 => "Could not load songs",
                2 => "Metrolist is not ready",
                _ => "No songs found",
            }
        };
        return empty_view(b, flush, Kind::List, m.list_title(), text, false, true);
    }
    room(b, flush)?;
    let page = list_page(b)?;
    let mut s = Screen {
        kind: Kind::List,
        page,
        ..EMPTY
    };
    s.title = heading(b, flush, page, m.list_title())?;
    status_bar(b, &mut s)?;
    for i in 0..m.item_count as usize {
        let item = &m.items[i];
        let detail = if item.artist().is_empty() {
            ""
        } else {
            item.artist()
        };
        s.rows[i] = focus_row(b, flush, page, item.title(), detail)?.0;
        s.row_ids[i] = item.id;
        s.row_count = (i + 1) as u8;
    }
    Ok(s)
}

/// A fixed status line at the bottom of a song list. It shows the play round trip: "Playing..." while the
/// phone works, then its ack or "no answer". Idle until `show_status` fills it.
fn status_bar(b: &mut Batch, s: &mut Screen) -> Result<(), LvError> {
    let bar = b.create(Class::Obj, ROOT)?;
    b.size(bar, SCREEN, 56)?;
    b.align(bar, Align::BottomMid, 0, 0)?;
    b.style(bar, Prop::BgColor, 0, surface())?;
    b.style(bar, Prop::BgOpa, 0, 0)?;
    b.style(bar, Prop::BorderWidth, 0, 0)?;
    b.style(bar, Prop::Radius, 0, 0)?;
    b.flags(bar, &[], &[Flag::Clickable, Flag::Scrollable])?;
    let t = b.create(Class::Label, bar)?;
    // Keep the entire line inside the lower chord of the round screen.
    b.size(t, 162, 34)?;
    b.style(t, Prop::TextFont, 0, F24 as i32)?;
    b.long_mode(t, LongMode::Scroll)?;
    b.style(t, Prop::TextAlign, 0, 2)?; // LV_TEXT_ALIGN_CENTER
    b.style(t, Prop::TextColor, 0, muted())?;
    b.text(t, "")?;
    b.align(t, Align::Center, 0, 2)?;
    b.flags(t, &[], &[Flag::Clickable, Flag::Scrollable])?;
    s.status = bar;
    s.hint = t;
    Ok(())
}

/// Fills (text non-empty) or clears the song list's fixed status line.
pub fn show_status(b: &mut Batch, s: &Screen, text: &str) -> Result<(), LvError> {
    if s.hint == ROOT || s.status == ROOT {
        return Ok(());
    }
    b.text(s.hint, text)?;
    b.style(
        s.status,
        Prop::BgOpa,
        0,
        if text.is_empty() { 0 } else { 255 },
    )
}

/// A failed draw does not identify a specific loader version.
pub fn notice(b: &mut Batch, flush: Flush) -> Result<Screen, LvError> {
    room(b, flush)?;
    let mut s = Screen {
        kind: Kind::Home,
        ..EMPTY
    };
    let body = page_black(b, ROOT)?;
    s.page = body;
    s.hint = hint(
        b,
        flush,
        body,
        "Could not draw this screen. Reopen Metrolist.",
    )?;
    Ok(s)
}

const QUEUE_EMPTY: &str = "Nothing queued";

// WP2 1.0.0.73 bt_watch.res pictures 1661 (phone/watch) and 849 (Music).
// Convert to aligned little-endian pixels at compile time.
const fn pixels<const N: usize>(bytes: &[u8]) -> [u16; N] {
    assert!(bytes.len() == N * 2);
    let mut out = [0; N];
    let mut i = 0;
    while i < N {
        out[i] = u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        i += 1;
    }
    out
}
pub fn empty_view(
    b: &mut Batch,
    flush: Flush,
    kind: Kind,
    title: &str,
    message: &str,
    phone: bool,
    back: bool,
) -> Result<Screen, LvError> {
    room(b, flush)?;
    let page = page_black(b, ROOT)?;
    let mut s = Screen {
        kind,
        page,
        ..EMPTY
    };
    room(b, flush)?;
    if phone {
        s.title = centred(b, page, 30, 406, 50, title, WHITE, Some(F36))?;
        s.hint = centred(b, page, 80, 372, 36, message, muted(), Some(F24))?;
    } else {
        s.title = centred(b, page, -143, 172, 46, title, highlight(), Some(F36))?;
        b.long_mode(s.title, LongMode::Scroll)?;
        s.hint = centred(b, page, 44, 410, 52, message, WHITE, None)?;
        if kind == Kind::Queue && message == QUEUE_EMPTY {
            room(b, flush)?;
            s.next = round_btn(b, page, 76, 0, 133, card_fill(), 255)?;
            b.size(s.next, 268, 76)?;
            centred(b, s.next, 6, 254, 44, "Browse music", WHITE, None)?;
        }
    }
    room(b, flush)?;
    if back {
        s.back_btn = back_button(b, flush)?;
    }
    Ok(s)
}

fn hint(b: &mut Batch, flush: Flush, page: Obj, text: &str) -> Result<Obj, LvError> {
    room(b, flush)?;
    let l = b.create(Class::Label, page)?;
    b.size(l, ROW_W - 48, 96)?;
    b.long_mode(l, LongMode::Wrap)?;
    b.style(l, Prop::TextFont, 0, F24 as i32)?;
    b.style(l, Prop::TextColor, 0, muted())?;
    b.style(l, Prop::TextAlign, 0, 2)?;
    b.text(l, text)?;
    b.align(l, Align::Center, 0, 20)?;
    b.flags(l, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(l)
}

fn page_black(b: &mut Batch, parent: Obj) -> Result<Obj, LvError> {
    let page = b.create(Class::Obj, parent)?;
    b.size(page, SCREEN, SCREEN)?;
    for p in [
        Prop::PadTop,
        Prop::PadBottom,
        Prop::PadLeft,
        Prop::PadRight,
        Prop::BorderWidth,
        Prop::Radius,
    ] {
        b.style(page, p, 0, 0)?;
    }
    b.style(page, Prop::BgColor, 0, surface())?;
    b.style(page, Prop::BgOpa, 0, 255)?;
    b.flags(page, &[], &[Flag::Scrollable])?;
    // the crown comes to the app (the volume), the page does not scroll
    b.knob(page)?;
    Ok(page)
}

/// A stock page is transparent and relies on the loader's black screen behind it; a screen of this app paints its own
/// black, so one that is left behind (or not yet deleted) can never show through the next.
fn opaque(b: &mut Batch, page: Obj) -> Result<(), LvError> {
    b.style(page, Prop::BgColor, 0, surface())?;
    b.style(page, Prop::BgOpa, 0, 255)
}

/// A centred label whose `y` is its own centre on the screen, so a negative `y` sits above the middle.
fn centred(
    b: &mut Batch,
    parent: Obj,
    y: i16,
    w: i32,
    h: i32,
    text: &str,
    colour: i32,
    font: Option<u8>,
) -> Result<Obj, LvError> {
    let l = b.create(Class::Label, parent)?;
    b.size(l, w, h)?;
    b.long_mode(l, LongMode::Dot)?;
    b.style(l, Prop::TextAlign, 0, 2)?;
    b.style(
        l,
        Prop::TextColor,
        0,
        if colour == WHITE {
            foreground()
        } else {
            colour
        },
    )?;
    if let Some(f) = font {
        b.style(l, Prop::TextFont, 0, f as i32)?;
    }
    b.text(l, text)?;
    b.align(l, Align::Center, 0, y)?;
    b.flags(l, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(l)
}

fn round_btn(
    b: &mut Batch,
    parent: Obj,
    size: i32,
    x: i16,
    y: i16,
    fill: i32,
    opa: i32,
) -> Result<Obj, LvError> {
    let btn = b.create(Class::Btn, parent)?;
    b.size(btn, size, size)?;
    b.align(btn, Align::Center, x, y)?;
    b.style(btn, Prop::Radius, 0, CIRCLE)?;
    b.style(btn, Prop::BgColor, 0, fill)?;
    b.style(btn, Prop::BgOpa, 0, opa)?;
    b.style(btn, Prop::BgColor, stock::PRESSED, foreground())?;
    // Dim: the icon keeps its black plate while the button lights up behind it, so a strong flash would show the plate.
    b.style(btn, Prop::BgOpa, stock::PRESSED, 40)?;
    b.style(btn, Prop::BorderWidth, 0, 0)?;
    b.events(btn, &[Ev::Clicked])?;
    Ok(btn)
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub theme: u8,
    pub artwork: bool,
    pub app_colors: bool,
    pub source: u8,
}
impl Layout {
    /// Reads a saved layout. `H` is this version's (three themes); `G` and `P` are older saves, which only know
    /// Soft Focus and Material You.
    pub fn load(bytes: &[u8]) -> (Self, u8) {
        let [tag, flags] = [bytes[0], bytes[1]];
        if tag == b'H' {
            return (
                Self {
                    theme: match flags & 3 {
                        2 => 4,
                        _ => 1,
                    },
                    artwork: flags & 32 != 0,
                    app_colors: flags & 64 == 0,
                    source: 0,
                },
                (flags >> 2) & 7,
            );
        }
        let eq = match tag {
            b'P' => (flags >> 4) & 3,
            b'G' => (flags >> 2) & 7,
            _ => 2,
        };
        let old = if tag == b'G' { flags & 3 } else { 0 };
        let artwork = if tag == b'G' && flags & 64 != 0 {
            flags & 128 != 0
        } else {
            old == 0 || flags & 32 != 0
        };
        (
            Self {
                theme: 1,
                artwork,
                source: 0,
                // Bit 5 was only used by legacy saves without the split artwork flag.
                app_colors: tag != b'G' || flags & 64 == 0 || flags & 32 == 0,
            },
            eq,
        )
    }
    pub fn save(self, eq: u8) -> [u8; 2] {
        // The theme index in bits 0-1 (0 Material You, 1 Soft Focus, 2 Disc), the preset in 2-4, artwork in 5 and
        // the app colours in 6. An old build reads this as a legacy save: Material You, artwork on.
        [
            b'H',
            (match self.theme {
                4 => 2,
                _ => 1,
            }) | ((eq & 7) << 2)
                | (u8::from(self.artwork) << 5)
                | (u8::from(!self.app_colors) << 6),
        ]
    }
    pub fn request(self) -> u8 {
        // Every theme wants the artwork rows: Soft and Disc both build their band gradient from them (Soft draws
        // the sharp strips only when the artwork toggle is on).
        1
    }
}

pub const THEMES: [u8; 2] = [1, 4];

/// One row of the settings list: a card the width of the page, a label on the left and an optional value on the right.
/// The rows stack in the scrolling column, so nothing here is positioned by hand.
fn setting_row(
    b: &mut Batch,
    page: Obj,
    label: &str,
    value: &str,
    filled: bool,
) -> Result<Obj, LvError> {
    let row = b.create(Class::Btn, page)?;
    b.size(row, ROW_W, 68)?;
    b.style(row, Prop::Radius, 0, 26)?;
    b.style(row, Prop::BorderWidth, 0, 0)?;
    b.style(row, Prop::BgColor, 0, if filled { highlight() } else { card_fill() })?;
    b.style(row, Prop::BgOpa, 0, 255)?;
    b.style(row, Prop::BgColor, stock::PRESSED, foreground())?;
    b.style(row, Prop::BgOpa, stock::PRESSED, 40)?;
    b.events(row, &[Ev::Clicked])?;
    let ink = if filled { on_highlight() } else { foreground() };
    let l = b.create(Class::Label, row)?;
    b.size(l, ROW_W - 150, 34)?;
    b.text(l, label)?;
    b.style(l, Prop::TextFont, 0, F24 as i32)?;
    b.style(l, Prop::TextColor, 0, ink)?;
    b.style(l, Prop::TextAlign, 0, 0)?;
    b.align(l, Align::LeftMid, 26, 0)?;
    b.flags(l, &[], &[Flag::Clickable, Flag::Scrollable])?;
    if !value.is_empty() {
        let v = b.create(Class::Label, row)?;
        b.size(v, 120, 34)?;
        b.text(v, value)?;
        b.style(v, Prop::TextFont, 0, F24 as i32)?;
        b.style(v, Prop::TextColor, 0, ink)?;
        b.style(v, Prop::TextAlign, 0, 3)?;
        b.align(v, Align::RightMid, -26, 0)?;
        b.flags(v, &[], &[Flag::Clickable, Flag::Scrollable])?;
    }
    Ok(row)
}

/// A section heading in the settings list: a quiet label the rows below it belong to.
fn section_head(b: &mut Batch, page: Obj, text: &str) -> Result<(), LvError> {
    let l = b.create(Class::Label, page)?;
    b.size(l, ROW_W, 30)?;
    b.text(l, text)?;
    b.style(l, Prop::TextFont, 0, F24 as i32)?;
    b.style(l, Prop::TextColor, 0, muted())?;
    b.style(l, Prop::TextAlign, 0, 0)?;
    b.style(l, Prop::PadLeft, 0, 12)?;
    b.flags(l, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(())
}

/// The settings page: a scrolling list (the stock page, so the crown and a drag scroll it), in sections: the player
/// styles, then appearance (artwork, colours and the colour source). Rows are thick cards with a gap between them.
pub fn style_page(b: &mut Batch, flush: Flush, layout: Layout) -> Result<Screen, LvError> {
    room(b, flush)?;
    let page = list_page(b)?;
    let mut s = Screen {
        kind: Kind::Style,
        page,
        ..EMPTY
    };
    s.title = heading(b, flush, page, "Settings")?;
    const SOURCES: [&str; SWATCHES.len() + 1] = [
        "Metrolist",
        "Coral",
        "Amber",
        "Honey",
        "Lime",
        "Mint",
        "Lagoon",
        "Ocean",
        "Iris",
        "Orchid",
        "Nothing Red",
        "White",
    ];
    // Player section: the three styles.
    section_head(b, page, "Player")?;
    for (i, name) in ["Soft Focus", "Disc"].iter().enumerate() {
        room(b, flush)?;
        let selected = layout.theme == THEMES[i];
        s.rows[i] = setting_row(b, page, name, if selected { "Using" } else { "" }, selected)?;
    }
    // Appearance section: artwork, the Material You colours, and the colour source.
    room(b, flush)?;
    section_head(b, page, "Appearance")?;
    room(b, flush)?;
    s.rows[2] = setting_row(b, page, "Artwork", if layout.artwork { "On" } else { "Off" }, false)?;
    room(b, flush)?;
    s.rows[3] = setting_row(b, page, "Material You colors", if layout.app_colors { "On" } else { "Off" }, false)?;
    room(b, flush)?;
    s.rows[4] = setting_row(b, page, "Color", SOURCES[usize::from(valid_source(layout.source))], false)?;
    s.row_count = 5;
    s.back_btn = back_button(b, flush)?;
    Ok(s)
}

pub fn colors_page(b: &mut Batch, flush: Flush, layout: Layout) -> Result<Screen, LvError> {
    room(b, flush)?;
    let page = page_black(b, ROOT)?;
    let mut s = Screen {
        page,
        kind: Kind::Colors,
        ..EMPTY
    };
    centred(b, page, -143, 196, 46, "App color", highlight(), Some(F36))?;
    // Stagger the shorter row by half a key as the dial narrows.
    const KEYS: [(i16, i16); 11] = [
        (-111, -56),
        (-37, -56),
        (37, -56),
        (111, -56),
        (185, -56),
        (-148, 25),
        (-74, 25),
        (0, 25),
        (74, 25),
        (-185, -56),
        (148, 25),
    ];
    let auto = layout.source == 0;
    let row = round_btn(
        b,
        page,
        74,
        0,
        133,
        if auto { highlight() } else { card_fill() },
        255,
    )?;
    b.size(row, 246, 74)?;
    centred(
        b,
        row,
        6,
        160,
        34,
        "Metrolist",
        if auto { on_highlight() } else { foreground() },
        Some(F24),
    )?;
    s.rows[0] = row;
    for (i, c) in SWATCHES.iter().enumerate() {
        room(b, flush)?;
        let (x, y) = KEYS[i];
        let o = round_btn(b, page, 66, x, y, c[0] as i32, 255)?;
        if i + 1 == usize::from(layout.source) {
            let dot = b.create(Class::Obj, o)?;
            b.size(dot, 26, 26)?;
            b.align(dot, Align::Center, 0, 0)?;
            b.style(dot, Prop::Radius, 0, CIRCLE)?;
            b.style(dot, Prop::BorderWidth, 0, 0)?;
            b.style(dot, Prop::BgColor, 0, 0)?;
            b.style(dot, Prop::BgOpa, 0, 255)?;
            b.flags(dot, &[], &[Flag::Scrollable, Flag::Clickable])?;
        }
        s.rows[i + 1] = o;
    }
    s.row_count = (SWATCHES.len() + 1) as u8;
    s.back_btn = back_button(b, flush)?;
    Ok(s)
}

const BANDS: usize = 80;
pub type Cover = [u16; 4];
pub type Artwork = [u16; 68 * 68];

// M1Z row 255 carries 60 blurred cells, omitting the corners outside the dial.
pub fn decode_blur(px: &mut Artwork, data: &[u8]) {
    let mut pairs = data.chunks_exact(2);
    for i in 0..64 {
        if !matches!(i, 0 | 7 | 56 | 63) {
            if let Some(v) = pairs.next() {
                px[i] = u16::from_le_bytes([v[0], v[1]]);
            }
        }
    }
    for (i, j) in [(0, 1), (7, 6), (56, 57), (63, 62)] {
        px[i] = px[j];
    }
    for y in (2..66).rev() {
        for x in (2..66).rev() {
            px[y * 68 + x] = px[(y - 2) / 8 * 8 + (x - 2) / 8];
        }
    }
}

#[test]
fn soft_cover_grid() {
    let mut px = [0; 68 * 68];
    let mut raw = [0; 120];
    for i in 0..60 {
        raw[2 * i] = i as u8 + 1;
    }
    decode_blur(&mut px, &raw);
    assert_eq!(
        [
            sample(&px, 0),
            sample(&px, 1),
            sample(&px, 8),
            sample(&px, 63)
        ],
        [1, 1, 7, 60]
    );
}

/// Expand backwards so unread source pixels are never overwritten.
pub fn expand(px: &mut Artwork) {
    for y in (0..68).rev() {
        for x in (0..68).rev() {
            px[y * 68 + x] = px[((y * 48 + 24) / 68) * 48 + (x * 48 + 24) / 68];
        }
    }
    // Compact each strip in place, leaving the centre and row offsets intact.
    for (y, h, inset) in STRIPS {
        for i in 0..h {
            let start = (y + i) * 68 + inset;
            px.copy_within(start..start + 68 - 2 * inset, y * 68 + i * (68 - 2 * inset));
        }
    }
}

// RGB565 has no alpha. Seven strips leave the corners transparent even
// over a moving background. The eighth image slot is the play glyph.
const STRIPS: [(usize, usize, usize); 7] = [
    (0, 1, 6),
    (1, 2, 3),
    (3, 3, 1),
    (6, 56, 0),
    (62, 3, 1),
    (65, 2, 3),
    (67, 1, 6),
];

#[test]
fn rounded_cover_is_symmetric() {
    let mut px = [0; 68 * 68];
    for i in 0..48 * 48 {
        px[i] = i as u16;
    }
    expand(&mut px);
    let mut end = 0;
    for (y, h, inset) in STRIPS {
        assert_eq!(y, end);
        assert!(STRIPS.contains(&(68 - y - h, h, inset)));
        for j in 0..h {
            for x in inset..68 - inset {
                assert_eq!(
                    px[68 * y + j * (68 - 2 * inset) + x - inset],
                    ((((y + j) * 48 + 24) / 68) * 48 + (x * 48 + 24) / 68) as u16
                );
            }
        }
        end = y + h;
    }
    assert_eq!(end, 68);
}

fn sample(px: &Artwork, q: usize) -> u16 {
    let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
    for y in 0..8 {
        let row = (q / 8 * 8 + y + 2).clamp(6, 61) * 68 + q % 8 * 8 + 2;
        for x in 0..8 {
            let v = px[row + x] as u32;
            r += v >> 11;
            g += (v >> 5) & 63;
            b += v & 31;
        }
    }
    (((r / 64) << 11) | ((g / 64) << 5) | (b / 64)) as u16
}

pub fn track_seed(m: &Model) -> u16 {
    m.now
        .title()
        .bytes()
        .chain(m.now.artist().bytes())
        .fold(m.now.colour, |h, c| {
            h.wrapping_mul(257).rotate_left(5) ^ c as u16
        })
}

pub fn theme_seed(m: &Model, _mode: u8) -> u16 {
    track_seed(m)
}

/// The gradient's stops per axis: fine enough that the bands track the artwork's colour field, not just its
/// two dominant tones.
const STOPS: usize = 20;

/// The average colour of a band of artwork rows (for the vertical strips) or columns (for the horizontal ones).
/// Every second pixel is read: the average of 34 samples per line is plenty for a band the loader smooths anyway.
fn axis_avg(px: &Artwork, at: usize, len: usize, rows: bool) -> u16 {
    let mut r = 0u32;
    let mut g = 0u32;
    let mut b = 0u32;
    let mut n = 0u32;
    for d in 0..len {
        let t = (at + d).clamp(2, 65);
        for e in (0..68).step_by(2) {
            let v = px[if rows { t * 68 + e } else { e * 68 + t }] as u32;
            r += v >> 11;
            g += (v >> 5) & 63;
            b += v & 31;
        }
        n += 34;
    }
    (((r / n) << 11) | ((g / n) << 5) | (b / n)) as u16
}

pub fn background(
    b: &mut Batch,
    flush: Flush,
    s: &Screen,
    art: Option<&Artwork>,
    cover: Cover,
    seed: u16,
) -> Result<(), LvError> {
    let palette = if cover != [0; 4] {
        cover
    } else {
        // Fallback while the phone resolves artwork, or for tracks without covers.
        const PALETTES: [Cover; 4] = [
            [0x7092, 0xba90, 0x234f, 0x1808],
            [0x12b3, 0x4276, 0x8215, 0x0847],
            [0xb346, 0x98d0, 0x4951, 0x18aa],
            [0x148e, 0x126f, 0x4214, 0x1049],
        ];
        PALETTES[((seed ^ s.palette_seed) & 3) as usize]
    };
    // Project the artwork onto each axis: each stop is the average of a few rows (vertical bands) or columns
    // (horizontal ones). The compositor combines the two ramps without a 424 KiB framebuffer.
    for axis in 0..2 {
        let mut stops = [0u16; STOPS];
        for (k, stop) in stops.iter_mut().enumerate() {
            *stop = if let Some(px) = art {
                let at = 2 + k * 64 / (STOPS - 1);
                axis_avg(px, at, 64 / (STOPS - 1) + 1, axis == 0)
            } else {
                let order = if axis == 0 { [0, 1, 3] } else { [2, 0, 1] };
                let n = k * 14 / (STOPS - 1);
                mix(
                    palette[order[n / 7]],
                    palette[order[(n / 7 + 1).min(2)]],
                    (n % 7 * 32 / 7) as u32,
                )
            };
        }
        let old = stops;
        for k in 1..STOPS - 1 {
            stops[k] = mix(old[k], mix(old[k - 1], old[k + 1], 16), 16);
        }
        for i in 0..40 {
            room(b, flush)?;
            let n = (i as usize * (STOPS - 1) * 32 / 39).min((STOPS - 1) * 32 - 1);
            let c = mix(stops[n / 32], stops[n / 32 + 1], (n % 32) as u32);
            let tint = mix(0, c, if s.mode == 1 { 15 } else { 14 });
            b.style(s.bands[axis * 40 + i], Prop::BgColor, 0, tint as i32)?;
        }
    }
    Ok(())
}

// Leave room between RGB565 components for fixed-point interpolation.
fn spread(c: u16) -> u32 {
    (c as u32 & 0xf81f) | ((c as u32 & 0x7e0) << 16)
}
fn compact(c: u32) -> u16 {
    ((c & 0xf81f) | ((c >> 16) & 0x7e0)) as u16
}
fn mix(a: u16, b: u16, t: u32) -> u16 {
    compact((spread(a) * (32 - t) + spread(b) * t) >> 5)
}

pub fn set_art(
    b: &mut Batch,
    s: &mut Screen,
    px: Option<&'static Artwork>,
    title: &str,
) -> Result<(), LvError> {
    for image in &mut s.thumbnail {
        if *image != ROOT {
            b.del(*image)?;
            *image = ROOT;
        }
    }
    let mut dx = 0;
    if s.show_art {
        if let Some(pixels) = px {
            for (handle, (y, h, inset)) in s.thumbnail.iter_mut().zip(STRIPS) {
                let w = 68 - 2 * inset;
                *handle = b.image(s.page)?;
                b.set_image(*handle, &pixels[68 * y..68 * y + w * h], w as u16, h as u16)?;
                b.align(
                    *handle,
                    Align::TopMid,
                    -110,
                    233 + TITLE_Y + 21 - 34 + y as i16,
                )?;
                b.flags(*handle, &[], &[Flag::Clickable, Flag::Scrollable])?;
            }
            dx = 40;
        }
    }
    s.title_width = TITLE_BOX - 2 * dx;
    for (o, h) in [
        (s.title, TITLE_H),
        (s.title_window, TITLE_H),
        (s.artist, ARTIST_H),
    ] {
        b.size(o, s.title_width, h)?;
        b.style(o, Prop::TranslateX, 0, dx)?;
    }
    show_track(b, s, title)
}

/// The seek overlay: a big ring around the face with the position and the two times on it. Built hidden on every
/// player; the radial drag reveals it and [App's touch handlers](../main.rs) update it live.
fn seek_overlay(b: &mut Batch, flush: Flush, parent: Obj) -> Result<(Obj, Obj, Obj), LvError> {
    room(b, flush)?;
    let ring = b.create(Class::Arc, parent)?;
    b.size(ring, 396, 396)?;
    b.align(ring, Align::Center, 0, 0)?;
    b.angles(ring, 0, 360, 270)?;
    b.value(ring, 0, false)?;
    for (part, colour) in [(0, mix(0, 0xFFFF, 6)), (stock::INDICATOR, 0xFFFF)] {
        b.style(ring, Prop::ArcColor, part, colour as i32)?;
        b.style(ring, Prop::ArcOpa, part, 255)?;
        b.style(ring, Prop::ArcWidth, part, 14)?;
        b.style(ring, Prop::ArcRounded, part, 1)?;
    }
    b.style(ring, Prop::BgOpa, stock::KNOB, 0)?;
    b.flags(ring, &[Flag::Hidden], &[])?;
    room(b, flush)?;
    let time = b.create(Class::Label, parent)?;
    b.size(time, 300, 64)?;
    b.style(time, Prop::TextFont, 0, F48 as i32)?;
    b.style(time, Prop::TextColor, 0, WHITE)?;
    b.style(time, Prop::TextAlign, 0, 2)?;
    b.text(time, "")?;
    b.align(time, Align::Center, 0, -26)?;
    b.flags(time, &[Flag::Hidden], &[])?;
    room(b, flush)?;
    let total = b.create(Class::Label, parent)?;
    b.size(total, 240, 34)?;
    b.style(total, Prop::TextFont, 0, F24 as i32)?;
    b.style(total, Prop::TextColor, 0, muted())?;
    b.style(total, Prop::TextAlign, 0, 2)?;
    b.text(total, "")?;
    b.align(total, Align::Center, 0, 44)?;
    b.flags(total, &[Flag::Hidden], &[])?;
    Ok((ring, time, total))
}

/// Reveals the seek overlay with the position (`0..=100`) and the two times.
pub fn seek_show(b: &mut Batch, s: &Screen, pos: u8, seconds: u32, total: u32) -> Result<(), LvError> {
    if s.seek_ring == ROOT {
        return Ok(());
    }
    let mut buf = [0; 7];
    b.value(s.seek_ring, pos as i32, false)?;
    b.text(s.seek_time, time_text(seconds, &mut buf))?;
    b.text(s.seek_total, time_text(total, &mut buf))?;
    b.flags(s.seek_ring, &[], &[Flag::Hidden])?;
    b.flags(s.seek_time, &[], &[Flag::Hidden])?;
    b.flags(s.seek_total, &[], &[Flag::Hidden])?;
    Ok(())
}

/// Hides the seek overlay again.
pub fn seek_hide(b: &mut Batch, s: &Screen) -> Result<(), LvError> {
    if s.seek_ring == ROOT {
        return Ok(());
    }
    b.flags(s.seek_ring, &[Flag::Hidden], &[])?;
    b.flags(s.seek_time, &[Flag::Hidden], &[])?;
    b.flags(s.seek_total, &[Flag::Hidden], &[])?;
    Ok(())
}

pub fn controller(
    b: &mut Batch,
    flush: Flush,
    m: &Model,
    layout: Layout,
    cover: Cover,
    palette_seed: u16,
    roles: [u16; 5],
    art: Option<&'static Artwork>,
) -> Result<Screen, LvError> {
    if layout.theme == 4 {
        return disc_player(b, flush, m, layout, cover, palette_seed, roles, art, &mut ROOT);
    }
    controller_inner(b, flush, m, layout, cover, palette_seed, roles, art)
}

fn controller_inner(
    b: &mut Batch,
    flush: Flush,
    m: &Model,
    layout: Layout,
    cover: Cover,
    palette_seed: u16,
    _roles: [u16; 5],
    art: Option<&'static Artwork>,
) -> Result<Screen, LvError> {
    room(b, flush)?;
    let mut s = Screen {
        kind: Kind::Controller,
        palette_seed,
        mode: layout.theme,
        show_art: layout.artwork,
        ..EMPTY
    };
    let body = page_black(b, ROOT)?;
    s.page = body;
    b.flags(body, &[Flag::Hidden], &[])?;
    {
        let count = 80;
        for (i, band) in s.bands.iter_mut().take(count).enumerate() {
            room(b, flush)?;
            *band = b.create(Class::Obj, body)?;
            b.style(*band, Prop::BorderWidth, 0, 0)?;
            let k = (i % 40) as i32;
            let start = k * 466 / 40;
            let len = (k + 1) * 466 / 40 - start;
            let (w, h, x, y) = if i < 40 {
                (470, len, -2, start)
            } else {
                (len, 470, start, -2)
            };
            b.size(*band, w, h)?;
            b.align(*band, Align::TopLeft, x as i16, y as i16)?;
            b.style(*band, Prop::Radius, 0, 2)?;
            b.style(*band, Prop::BgOpa, 0, if i < 40 { 255 } else { 104 })?;
            b.flags(*band, &[], &[Flag::Clickable, Flag::Scrollable])?;
        }

        flush(b)?;
    }
    let [surface, play_ink, side, side_ink, text] = [0, 0, WHITE, WHITE, WHITE];
    let primary = WHITE;
    let buttons = (side, side_ink, false);
    b.style(body, Prop::BgColor, 0, surface)?;
    let lift = 6;
    // One line each: the title centred when it fits and a marquee when it does not, never wrapped (a second line would
    // push the artist down into the play disc).
    s.title = centred(
        b,
        body,
        TITLE_Y + lift,
        s.title_width,
        TITLE_H,
        m.now.title(),
        text,
        Some(F36),
    )?;
    (s.title_window, s.title_roll) = scroller(
        b,
        body,
        TITLE_Y + lift,
        s.title_width,
        TITLE_H,
        m.now.title(),
        text,
        F36,
    )?;
    s.artist = centred(
        b,
        body,
        ARTIST_Y + lift,
        s.title_width,
        ARTIST_H,
        m.now.artist(),
        text,
        Some(F24),
    )?;
    b.style(s.artist, Prop::TextOpa, 0, 184)?;
    b.long_mode(s.artist, LongMode::Scroll)?;
    flush(b)?;
    set_art(b, &mut s, art, m.now.title())?;

    room(b, flush)?;
    // A narrow visible rail with an independent, fingertip-height touch target.
    for visible in [true, false] {
        let bar = b.create(Class::Slider, body)?;
        b.size(bar, 212, if visible { 8 } else { 52 })?;
        b.align(bar, Align::Center, 0, 72)?;
        b.range(bar, 0, 100)?;
        b.style(bar, Prop::BorderWidth, 0, 0)?;
        for part in [0, stock::INDICATOR, stock::KNOB] {
            b.style(
                bar,
                Prop::BgOpa,
                part,
                if !visible || part == stock::KNOB {
                    0
                } else if part == 0 {
                    77
                } else {
                    255
                },
            )?;
        }
        if visible {
            b.style(bar, Prop::BgColor, 0, primary)?;
            b.style(bar, Prop::Radius, 0, CIRCLE)?;
            b.style(bar, Prop::Radius, stock::INDICATOR, CIRCLE)?;
            b.flags(bar, &[], &[Flag::Clickable, Flag::Scrollable])?;
            s.rail = bar;
        } else {
            b.events(bar, &[Ev::Pressed, Ev::ValueChanged, Ev::Released])?;
            s.progress = bar;
        }
    }
    room(b, flush)?;
    for (x, target) in [(-155, &mut s.elapsed), (155, &mut s.total)] {
        *target = centred(b, body, 0, 96, 32, "", text, Some(F24))?;
        b.style(*target, Prop::TextOpa, 0, 191)?;
        b.align(*target, Align::Center, x, 76)?;
    }
    room(b, flush)?;
    b.style(s.rail, Prop::BgColor, stock::INDICATOR, primary)?;
    let dy = DISC_Y;
    s.prev = action(b, flush, body, -SIDE_X, dy, 0, buttons)?;
    s.next = action(b, flush, body, SIDE_X, dy, 1, buttons)?;
    s.vol = action(b, flush, body, 0, BOTTOM_Y, 4, buttons)?;
    s.queue_btn = action(b, flush, body, PILL_3X, BOTTOM_Y, 2, buttons)?;
    s.out_btn = action(b, flush, body, -PILL_3X, BOTTOM_Y, 3, buttons)?;
    room(b, flush)?;
    s.play = round_btn(b, body, DISC, 0, dy, primary, 255)?;
    // The bitmap matte matches the disc. Keep it opaque through the press.
    b.style(s.play, Prop::BgColor, stock::PRESSED, primary)?;
    b.style(s.play, Prop::BgOpa, stock::PRESSED, 255)?;
    // Both bars share one visibility flag. No second bitmap in the app image.
    s.pause_icon = b.create(Class::Obj, s.play)?;
    b.size(s.pause_icon, 64, 72)?;
    b.align(s.pause_icon, Align::Center, 0, 0)?;
    for p in [
        Prop::BorderWidth,
        Prop::BgOpa,
        Prop::PadTop,
        Prop::PadBottom,
        Prop::PadLeft,
        Prop::PadRight,
    ] {
        b.style(s.pause_icon, p, 0, 0)?;
    }
    b.flags(s.pause_icon, &[], &[Flag::Clickable, Flag::Scrollable])?;
    for x in [-15, 15] {
        room(b, flush)?;
        let bar = b.create(Class::Obj, s.pause_icon)?;
        b.size(bar, 16, 56)?;
        b.align(bar, Align::Center, x, 0)?;
        b.style(bar, Prop::BorderWidth, 0, 0)?;
        b.style(bar, Prop::BgColor, 0, play_ink)?;
        b.style(bar, Prop::Radius, 0, 5)?;
        b.style(bar, Prop::BgOpa, 0, 255)?;
        b.flags(bar, &[], &[Flag::Clickable, Flag::Scrollable])?;
    }
    room(b, flush)?;
    s.play_icon = play_image(b, s.play, primary, play_ink)?;

    background(b, flush, &s, art, cover, theme_seed(m, layout.theme))?;
    let (sri, sti, sto) = seek_overlay(b, flush, body)?;
    s.seek_ring = sri;
    s.seek_time = sti;
    s.seek_total = sto;
    flush(b)?;
    b.knob(body)?;
    show_now(b, flush, &s, m, false)?;
    room(b, flush)?;
    b.flags(body, &[], &[Flag::Hidden])?;
    Ok(s)
}

/// A light card marks the current output. A tap moves the sound there: choosing
/// the watch starts the phone's stream to this app (`audio.rs`), choosing anything else stops it.
pub fn devices(b: &mut Batch, flush: Flush, m: &Model) -> Result<Screen, LvError> {
    if m.output_count == 0 {
        return empty_view(
            b,
            flush,
            Kind::Devices,
            "Play on",
            "No devices yet",
            false,
            true,
        );
    }
    room(b, flush)?;
    let page = list_page(b)?;
    let mut s = Screen {
        kind: Kind::Devices,
        page,
        ..EMPTY
    };
    s.title = heading(b, flush, page, "Play on")?;
    for i in 0..m.output_count as usize {
        let o = &m.outputs[i];
        let selected = m.output_sel != NONE && o.id == m.output_sel;
        let name = match o.label() {
            "Phone" | "This phone" | "Watch" | "" if !kind_text(o.kind).is_empty() => {
                kind_text(o.kind)
            }
            other => other,
        };
        let row = stock::focus_card(b, page, 88)?;
        list_fill(b, row, false)?;
        b.size(row, 360, 88)?;
        b.style(row, Prop::Radius, 0, 44)?;
        let title = b.create(Class::Label, row)?;
        b.size(title, 254, 44)?;
        b.long_mode(title, LongMode::Scroll)?;
        b.text(title, name)?;
        b.align(title, Align::LeftMid, 74, 5)?;
        let ink = if selected {
            on_highlight()
        } else {
            foreground()
        };
        b.style(title, Prop::TextColor, 0, ink)?;
        // Native shapes stay transparent on both the accent and normal card.
        let mut part = |x: i16, y: i16, w: i32, h: i32, border: i32| -> Result<(), LvError> {
            room(b, flush)?;
            let o = b.create(Class::Obj, row)?;
            b.size(o, w, h)?;
            b.align(o, Align::LeftMid, 26 + x, y)?;
            b.style(o, Prop::Radius, 0, 5)?;
            b.style(o, Prop::BorderWidth, 0, border)?;
            b.style(o, Prop::BorderColor, 0, ink)?;
            b.style(o, Prop::BgOpa, 0, if border == 0 { 255 } else { 0 })?;
            b.style(o, Prop::BgColor, 0, ink)?;
            b.flags(o, &[], &[Flag::Clickable, Flag::Scrollable])
        };
        match o.kind {
            OUT_PHONE => {
                part(5, 0, 24, 38, 3)?;
                part(13, 12, 8, 3, 0)?;
            }
            OUT_WATCH => {
                part(2, 0, 30, 28, 3)?;
                for y in [-17, 17] {
                    part(9, y, 16, 4, 0)?;
                }
            }
            OUT_CAST => {
                part(0, -3, 34, 24, 3)?;
                part(8, 14, 18, 3, 0)?;
            }
            _ => {
                part(1, 0, 32, 28, 3)?;
                for x in [1, 24] {
                    part(x, 8, 8, 16, 0)?;
                }
            }
        }
        b.flags(title, &[], &[Flag::Clickable, Flag::Scrollable])?;
        if selected {
            list_fill(b, row, true)?;
        }
        room(b, flush)?;
        s.rows[i] = row;
        s.row_ids[i] = o.id;
        s.row_count = (i + 1) as u8;
    }
    s.back_btn = back_button(b, flush)?;
    Ok(s)
}

/// The second line of an output row: what the device is, since a Cast receiver and a pair of buds both have names of
/// their own.
fn kind_text(kind: u8) -> &'static str {
    match kind {
        OUT_PHONE => "Phone speaker",
        OUT_EARPHONES => "Bluetooth",
        OUT_CAST => "Cast",
        OUT_WATCH => "Watch speaker",
        _ => "",
    }
}

pub fn queue(b: &mut Batch, flush: Flush, m: &Model) -> Result<Screen, LvError> {
    if m.queue_count == 0 {
        let text = if m.queue_ready {
            QUEUE_EMPTY
        } else {
            "Loading queue..."
        };
        return empty_view(b, flush, Kind::Queue, "Queue", text, false, true);
    }
    room(b, flush)?;
    let page = list_page(b)?;
    let mut s = Screen {
        kind: Kind::Queue,
        page,
        ..EMPTY
    };
    s.title = heading(b, flush, page, "Queue")?;
    for i in 0..m.queue_count as usize {
        let item = &m.queue[i];
        let detail = if item.artist().is_empty() {
            ""
        } else {
            item.artist()
        };
        let (row, artist) = focus_row(b, flush, page, item.title(), detail)?;
        s.queue_artists[i] = artist;
        s.queue_rows[i] = row;
        s.queue_count = (i + 1) as u8;
    }
    s.back_btn = back_button(b, flush)?;
    // The row batch may be nearly full. Reserve a fresh batch for up to 20 highlights.
    flush(b)?;
    show_queue(b, &s, m)?;
    Ok(s)
}

/// Slider for the selected output.
pub fn eq_label(eq: u8) -> &'static str {
    match eq {
        1 => "EQ: Soft",
        2 => "EQ: Warm",
        3 => "EQ: Bass",
        4 => "EQ: Custom",
        5 => "EQ: Vocals",
        6 => "EQ: Bright",
        7 => "EQ: Punch",
        _ => "EQ: Flat",
    }
}

pub fn update_eq(b: &mut Batch, s: &Screen, eq: u8, gains: [u8; 5]) -> Result<(), LvError> {
    b.text(s.hint, eq_label(eq))?;
    for (i, g) in gains.into_iter().enumerate() {
        update_band(b, s, i, g)?;
    }
    Ok(())
}

pub fn update_band(b: &mut Batch, s: &Screen, i: usize, g: u8) -> Result<(), LvError> {
    let delta = g as i16 - 9;
    let mut label = *b"+0";
    if delta < 0 {
        label[0] = b'-';
    } else if delta == 0 {
        label[0] = b' ';
    }
    label[1] += delta.unsigned_abs() as u8;
    b.text(s.values[i], core::str::from_utf8(&label).unwrap_or(""))?;
    b.value(s.rows[i], g as i32, false)?;
    b.style(
        s.rows[i],
        Prop::BgColor,
        stock::INDICATOR,
        if s.mode as usize == i {
            highlight()
        } else {
            mix(card_fill() as u16, highlight() as u16, 17) as i32
        },
    )?;
    Ok(())
}

pub fn equalizer(b: &mut Batch, flush: Flush, eq: u8, gains: [u8; 5]) -> Result<Screen, LvError> {
    let body = page_black(b, ROOT)?;
    let mut s = Screen {
        kind: Kind::Equalizer,
        mode: 2,
        page: body,
        ..EMPTY
    };
    centred(b, body, -143, 187, 46, "Sound", highlight(), Some(F36))?;
    for (i, name) in ["170", "380", "1.15k", "1.9k", "2.7k"]
        .into_iter()
        .enumerate()
    {
        room(b, flush)?;
        let x = (i as i16 - 2) * 76;
        let title = centred(b, body, 94, 76, 32, name, muted(), Some(F24))?;
        b.align(title, Align::Center, x, 94)?;
        s.values[i] = centred(b, body, -88, 74, 32, "", WHITE, Some(F24))?;
        b.align(s.values[i], Align::Center, x, -88)?;
        s.rows[i + 5] = title;
        for label in [title, s.values[i]] {
            b.flags(label, &[Flag::Clickable], &[])?;
            b.events(label, &[Ev::Pressed])?;
        }
        let bar = b.create(Class::Slider, body)?;
        s.rows[i] = bar;
        b.size(bar, 50, 138)?;
        b.align(bar, Align::Center, x, 0)?;
        b.range(bar, 0, 18)?;
        b.style(bar, Prop::BgOpa, stock::KNOB, 0)?;
        for (part, c) in [(0, card_fill()), (stock::INDICATOR, highlight())] {
            b.style(bar, Prop::BgColor, part, c)?;
            b.style(bar, Prop::Radius, part, CIRCLE)?;
            b.style(bar, Prop::BgOpa, part, 255)?;
        }
        b.events(bar, &[Ev::Pressed, Ev::ValueChanged, Ev::Released])?;
    }
    room(b, flush)?;
    s.row_count = 5;
    s.next = round_btn(b, body, 64, 0, 150, card_fill(), 255)?;
    b.size(s.next, 234, 64)?;
    s.hint = centred(b, s.next, 6, 220, 36, "", WHITE, Some(F24))?;
    b.flags(s.hint, &[], &[Flag::Clickable, Flag::Scrollable])?;
    s.back_btn = back_button(b, flush)?;
    room(b, flush)?;
    update_eq(b, &s, eq, gains)?;
    Ok(s)
}

/// A small native speaker glyph for the volume pills: box, widening cone and sound waves.
/// `loud` adds the second wave; all rects are the same solid ink as Disc's controls.
fn speaker_glyph(b: &mut Batch, flush: Flush, parent: Obj, ink: i32, loud: bool) -> Result<(), LvError> {
    disc_stroke(b, flush, parent, -9, 0, 4, 12, 1, ink)?;
    for i in 0..6 {
        let h = 4 + i * 2;
        disc_stroke(b, flush, parent, (-5 + i * 2) as i16, 0, 2, h, 1, ink)?;
    }
    disc_stroke(b, flush, parent, 9, 0, 2, if loud { 8 } else { 5 }, 1, ink)?;
    if loud {
        disc_stroke(b, flush, parent, 14, 0, 2, 12, 1, ink)?;
    }
    Ok(())
}

pub fn volume(b: &mut Batch, flush: Flush, level: u8, eq: u8) -> Result<Screen, LvError> {
    room(b, flush)?;
    let mut s = Screen {
        kind: Kind::Volume,
        ..EMPTY
    };
    let body = page_black(b, ROOT)?;
    s.page = body;
    room(b, flush)?;
    let slider = b.create(Class::Slider, body)?;
    centred(b, body, -142, 176, 48, "Volume", highlight(), Some(F36))?;
    b.size(slider, 344, 78)?;
    b.align(slider, Align::Center, 0, -43)?;
    b.range(slider, 0, VOL_STEPS)?;
    b.value(slider, (level as i32).min(VOL_STEPS), false)?;
    // White on the stock row grey, rather than the stock accent: this is the volume the phone will play at.
    for (part, colour) in [(0, card_fill()), (stock::INDICATOR, highlight())] {
        b.style(slider, Prop::BgColor, part, colour)?;
        b.style(slider, Prop::BgOpa, part, 255)?;
        b.style(slider, Prop::Radius, part, CIRCLE)?;
    }
    b.style(slider, Prop::BorderWidth, 0, 0)?;
    b.style(slider, Prop::BgOpa, stock::KNOB, 0)?;
    b.events(slider, &[Ev::Pressed, Ev::ValueChanged, Ev::Released])?;
    room(b, flush)?;
    s.prev = round_btn(b, body, 84, -116, 53, card_fill(), 255)?;
    speaker_glyph(b, flush, s.prev, WHITE, false)?;
    s.next = round_btn(b, body, 84, 116, 53, card_fill(), 255)?;
    speaker_glyph(b, flush, s.next, WHITE, true)?;
    s.hint = centred(b, body, 61, 142, 48, "", WHITE, Some(F36))?;
    room(b, flush)?;
    let eq_btn = round_btn(b, body, 68, 0, 144, card_fill(), 255)?;
    b.size(eq_btn, 246, 66)?;
    s.rows[0] = eq_btn;
    s.title = centred(b, eq_btn, 4, 226, 34, eq_label(eq), WHITE, Some(F24))?;
    b.flags(s.title, &[], &[Flag::Clickable, Flag::Scrollable])?;
    volume_labels(b, &s, level)?;
    s.volume = slider;
    s.back_btn = back_button(b, flush)?;
    Ok(s)
}

/// The search screen: the typed query and the app's own QWERTY keyboard. The Search key sends the query to the phone,
/// which answers with a list for `SEARCH_NODE`; the list screen draws the five best matches, so a tap plays from them
/// like any other song list.
pub fn search(b: &mut Batch, flush: Flush, query: &str) -> Result<Screen, LvError> {
    room(b, flush)?;
    let mut s = Screen {
        kind: Kind::Search,
        ..EMPTY
    };
    let body = page_black(b, ROOT)?;
    s.page = body;
    room(b, flush)?;
    let field = b.create(Class::Obj, body)?;
    b.size(field, SEARCH_BOX_W, SEARCH_BOX_H)?;
    b.align(field, Align::Center, 0, SEARCH_BOX_Y)?;
    b.style(field, Prop::Radius, 0, SEARCH_BOX_R)?;
    b.style(field, Prop::BgColor, 0, card_fill())?;
    b.style(field, Prop::BgOpa, 0, 255)?;
    b.style(field, Prop::BorderWidth, 0, 0)?;
    b.flags(field, &[], &[Flag::Clickable, Flag::Scrollable])?;
    s.query = centred(
        b,
        field,
        3,
        SEARCH_BOX_W - 28,
        30,
        if query.is_empty() { QUERY_HINT } else { query },
        if query.is_empty() { muted() } else { WHITE },
        Some(F24),
    )?;

    let rows = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
    for (r, letters) in rows.iter().enumerate() {
        let count = letters.len() as i32;
        for (i, ch) in letters.chars().enumerate() {
            let x = ((i as i32 * 2 - (count - 1)) * (SEARCH_KEY_W + SEARCH_KEY_GAP as i32)) / 2;
            let mut glyph = [0u8; 4];
            let label = ch.encode_utf8(&mut glyph);
            let key = search_key(
                b,
                flush,
                body,
                x as i16,
                KEY_Y[r],
                SEARCH_KEY_W,
                &*label,
                card_fill(),
            )?;
            s.keys[s.key_count as usize] = key;
            // The code is the letter's index in the alphabet, not its place in the row: `h` is 7 whatever row it is
            // on (the row index here is what made the bottom rows type the wrong letters).
            s.key_codes[s.key_count as usize] = ch as u8 - b'a';
            s.key_count += 1;
        }
    }
    // DEL, space and Search on one line, in the phone keyboard's order.
    let bottom: [(i16, i32, &str, u8, i32); 3] = [
        (-103, 64, "Del", KEY_DEL, card_fill()),
        (-18, 98, "Space", KEY_SPACE, card_fill()),
        (85, 100, "Search", KEY_GO, highlight()),
    ];
    s.back_btn = back_button(b, flush)?;
    b.align(s.back_btn, Align::TopLeft, 106, 42)?;
    centred(b, body, -155, 140, 48, "Search", highlight(), Some(F36))?;
    for (x, w, label, code, fill) in bottom {
        let key = search_key(b, flush, body, x, KEY_Y[3], w, label, fill)?;
        s.keys[s.key_count as usize] = key;
        s.key_codes[s.key_count as usize] = code;
        s.key_count += 1;
    }
    Ok(s)
}

/// One key of the search keyboard: a rounded stock button with a label. The app reads the tap, so no text area and no
/// loader input device are involved.
fn search_key(
    b: &mut Batch,
    flush: Flush,
    parent: Obj,
    x: i16,
    y: i16,
    w: i32,
    label: &str,
    fill: i32,
) -> Result<Obj, LvError> {
    room(b, flush)?;
    let key = b.create(Class::Btn, parent)?;
    b.size(key, w, SEARCH_KEY_H)?;
    b.align(key, Align::Center, x, y)?;
    b.style(key, Prop::Radius, 0, 12)?;
    b.style(key, Prop::BgColor, 0, fill)?;
    b.style(key, Prop::BgOpa, 0, 255)?;
    b.style(key, Prop::BgColor, stock::PRESSED, foreground())?;
    b.style(key, Prop::BgOpa, stock::PRESSED, 60)?;
    b.style(key, Prop::BorderWidth, 0, 0)?;
    if label == "Del" {
        b.events(key, &[Ev::Pressed, Ev::Released])?;
        symbol(b, flush, key, 4, 0)?;
        return Ok(key);
    }
    b.events(key, &[Ev::Clicked])?;
    let text = b.create(Class::Label, key)?;
    b.text(text, label)?;
    if fill == highlight() {
        b.style(text, Prop::TextColor, 0, on_highlight())?;
    }
    b.style(text, Prop::TextFont, 0, F24 as i32)?;
    b.align(
        text,
        Align::Center,
        0,
        if label.len() == 1 { -1 } else { 0 },
    )?;
    b.flags(text, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(key)
}

/// The query box follows the typed text; the hint stays grey until there is something to search.
pub fn show_query(b: &mut Batch, s: &Screen, query: &str, caret: usize) -> Result<(), LvError> {
    if s.query == ROOT {
        return Ok(());
    }
    let empty = query.is_empty();
    // Key input is ASCII. Centre the viewport around the insertion point.
    let pos = caret.min(query.len());
    // Reserve space for the caret and fit the actual lower-case keyboard.
    let (mut start, mut end) = (pos, pos);
    let mut left = SEARCH_BOX_W - 40;
    while start > 0 || end < query.len() {
        let before = start > 0 && (end == query.len() || pos - start <= end - pos);
        let idx = if before { start - 1 } else { end };
        left -= match query.as_bytes()[idx] {
            b'i' | b'l' | b' ' => 7,
            b'j' | b't' | b'f' | b'r' => 10,
            b'm' | b'w' => 22,
            _ => 15,
        };
        if left < 0 {
            break;
        }
        if before {
            start -= 1;
        } else {
            end += 1;
        }
    }
    let mut buf = [b'|'; crate::model::SEARCH_MAX + 1];
    buf[..pos - start].copy_from_slice(&query.as_bytes()[start..pos]);
    buf[pos - start + 1..=end - start].copy_from_slice(&query.as_bytes()[pos..end]);
    b.text(
        s.query,
        if empty {
            QUERY_HINT
        } else {
            core::str::from_utf8(&buf[..=end - start]).unwrap_or("")
        },
    )?;
    b.style(
        s.query,
        Prop::TextColor,
        0,
        if empty { muted() } else { foreground() },
    )
}

fn time_text(seconds: u32, out: &mut [u8; 7]) -> &str {
    let mut minutes = seconds / 60;
    out[4] = b':';
    out[5] = b'0' + (seconds % 60 / 10) as u8;
    out[6] = b'0' + (seconds % 10) as u8;
    let mut start = 4;
    while start > 0 {
        start -= 1;
        out[start] = b'0' + (minutes % 10) as u8;
        minutes /= 10;
        if minutes == 0 {
            break;
        }
    }
    core::str::from_utf8(&out[start..]).unwrap_or("")
}

pub fn timeline(b: &mut Batch, s: &Screen, pos: u8, duration: u16) -> Result<(), LvError> {
    if s.progress == ROOT {
        return Ok(());
    }
    let pos = pos.min(100);
    if s.rail != ROOT {
        b.value(s.rail, pos as i32, false)?;
    }
    // A player without time labels (Disc has none: the ring is the only time cue) must not write to ROOT: a record
    // on handle 0 is refused, and the refusal fails the whole batch that also reveals the page.
    if duration == 0 {
        if s.total != ROOT {
            b.text(s.total, "")?;
        }
        if s.elapsed != ROOT {
            percentage(b, s.elapsed, pos, false)?;
        }
        return Ok(());
    }
    let mut buf = [0; 7];
    if s.elapsed != ROOT {
        b.text(
            s.elapsed,
            time_text(duration as u32 * pos as u32 / 100, &mut buf),
        )?;
    }
    if s.total != ROOT {
        b.text(s.total, time_text(duration as u32, &mut buf))?;
    }
    Ok(())
}

#[test]
fn timeline_times() {
    let mut buf = [0; 7];
    for (seconds, expected) in [
        (0, "0:00"),
        (59, "0:59"),
        (60, "1:00"),
        (235, "3:55"),
        (65535, "1092:15"),
    ] {
        assert_eq!(time_text(seconds, &mut buf), expected);
    }
}

pub fn level_text(b: &mut Batch, label: Obj, level: u8) -> Result<(), LvError> {
    percentage(b, label, level, true)
}

fn percentage(b: &mut Batch, label: Obj, level: u8, prefix: bool) -> Result<(), LvError> {
    let mut text = *b"Volume 100%";
    let n = level.min(100);
    text[8] = b'0' + n / 10 % 10;
    text[9] = b'0' + n % 10;
    let start = if n == 100 {
        7
    } else if n >= 10 {
        8
    } else {
        9
    };
    text.copy_within(start.., 7);
    b.text(
        label,
        core::str::from_utf8(&text[if prefix { 0 } else { 7 }..18 - start]).unwrap_or("Volume"),
    )
}

fn volume_labels(b: &mut Batch, s: &Screen, level: u8) -> Result<(), LvError> {
    percentage(b, s.hint, level, false)
}

/// The volume screen follows the app's track, and says why a step did nothing ([`VOL_MSG`] again when it worked).
pub fn show_volume(b: &mut Batch, s: &Screen, level: u8, text: &str) -> Result<(), LvError> {
    if s.volume != ROOT {
        b.value(s.volume, (level as i32).min(VOL_STEPS), false)?;
    }
    if s.hint == ROOT {
        return Ok(());
    }
    if text == VOL_MSG {
        volume_labels(b, s, level)
    } else {
        b.text(s.hint, text)
    }
}

/// The pause icon while it plays, the play icon while it is paused: one flag record each, so the two can never be left
/// showing at once (with a record per piece, a batch that ran out between them did exactly that).
pub fn show_state(b: &mut Batch, s: &Screen, playing: bool) -> Result<(), LvError> {
    // `flags(set, clear)`. While it plays the pause bars are up, because a tap then pauses it; while it is paused, the
    // triangle is. (Read the other way round the two swap, which is exactly what a reversed button looks like.)
    let hidden = &[Flag::Hidden][..];
    let shown: &[Flag] = &[];
    if s.pause_icon != ROOT {
        let (set, clear) = if playing {
            (shown, hidden)
        } else {
            (hidden, shown)
        };
        b.flags(s.pause_icon, set, clear)?;
    }
    if s.play_icon != ROOT {
        let (set, clear) = if playing {
            (hidden, shown)
        } else {
            (shown, hidden)
        };
        b.flags(s.play_icon, set, clear)?;
    }
    Ok(())
}

/// The title's box: wide enough for about eighteen characters of the heading face, and narrow enough that its ends
/// stay clear of the loader's status bar, which sits centred at the top of every app and cannot be switched off.
pub const TITLE_BOX: i32 = 292;
/// A rough advance for one character of F36. Only used to decide whether the title has to scroll and how far the
/// marquee travels: a title this underestimates is ellipsised, one it overestimates scrolls a little and repeats.
const TITLE_CHAR: i32 = 20;

/// The title's width in px, as well as it can be told without measuring glyphs.
pub fn title_width(text: &str) -> i32 {
    (text.chars().count() as i32) * TITLE_CHAR
}

/// The marquee: a window the width of the title's box with a label as wide as the text inside it. [`roll_to`] slides
/// the label and the window cuts off whatever runs past it.
///
/// LVGL's own `SCROLL_CIRCULAR` was tried first and never ran here; a slide the app steps itself needs nothing from
/// the host's animation timer, only the loop the app already has.
fn scroller(
    b: &mut Batch,
    parent: Obj,
    y: i16,
    w: i32,
    h: i32,
    text: &str,
    colour: i32,
    font: u8,
) -> Result<(Obj, Obj), LvError> {
    let win = b.create(Class::Obj, parent)?;
    b.size(win, w, h)?;
    b.align(win, Align::Center, 0, y)?;
    b.style(win, Prop::BgOpa, 0, 0)?;
    b.style(win, Prop::BorderWidth, 0, 0)?;
    b.style(win, Prop::Radius, 0, 0)?;
    b.flags(win, &[], &[Flag::Clickable, Flag::Scrollable])?;
    // No size is set on the label: it keeps its content width, so the text is never wrapped or cut by the label
    // itself, only by the window around it.
    let l = b.create(Class::Label, win)?;
    b.style(
        l,
        Prop::TextColor,
        0,
        if colour == WHITE {
            foreground()
        } else {
            colour
        },
    )?;
    b.style(l, Prop::TextFont, 0, font as i32)?;
    b.text(l, text)?;
    b.align(l, Align::LeftMid, 0, 0)?;
    b.flags(l, &[Flag::Hidden], &[Flag::Clickable, Flag::Scrollable])?;
    Ok((win, l))
}

/// Update just the track header. Rebuilding the entire player would flash the
/// backdrop, release an active drag and stall the speaker on track changes.
/// Slide the marquee `x` px left of its start; 0 shows the beginning of the title.
pub fn roll_to(b: &mut Batch, s: &Screen, x: i16) -> Result<(), LvError> {
    if s.title_roll == ROOT {
        return Ok(());
    }
    b.style(s.title_roll, Prop::TranslateX, 0, -(x as i32))
}

/// The track's title: the centred label when it fits, the marquee when it does not. Only the label that is shown gets
/// the text, and the marquee always starts at the beginning of it.
pub fn show_track(b: &mut Batch, s: &Screen, text: &str) -> Result<(), LvError> {
    let fit = title_width(text) <= s.title_width;
    if s.title != ROOT {
        if fit {
            b.text(s.title, text)?;
        }
        b.flags(
            s.title,
            if fit { &[] } else { &[Flag::Hidden] },
            if fit { &[Flag::Hidden] } else { &[] },
        )?;
    }
    if s.title_roll != ROOT {
        if !fit {
            b.text(s.title_roll, text)?;
            roll_to(b, s, 0)?;
        }
        b.flags(
            s.title_roll,
            if fit { &[Flag::Hidden] } else { &[] },
            if fit { &[] } else { &[Flag::Hidden] },
        )?;
    }
    Ok(())
}

/// `HH:MM`.
#[cfg(test)]
pub fn clock_text(hour: u8, minute: u8, buf: &mut [u8; 5]) -> &str {
    *buf = [
        b'0' + hour / 10 % 10,
        b'0' + hour % 10,
        b':',
        b'0' + minute / 10 % 10,
        b'0' + minute % 10,
    ];
    core::str::from_utf8(buf).unwrap_or("")
}

/// The track, its state and the progress follow the model. `force` rewrites every label.
pub fn show_now(
    b: &mut Batch,
    _flush: Flush,
    s: &Screen,
    m: &Model,
    force: bool,
) -> Result<(), LvError> {
    // The title is not written here: a marquee restarts on every write, and the phone repeats the same title with each
    // progress frame. [`show_track`] is called only when the text really changed.
    if force && s.artist != ROOT {
        b.text(s.artist, m.now.artist())?;
    }
    if s.progress != ROOT {
        b.value(s.progress, m.now.pos.min(100) as i32, false)?;
    }
    if s.ring != ROOT {
        b.value(s.ring, m.now.pos.min(100) as i32, false)?;
    }
    show_state(b, s, m.now.playing)
}

/// The queue's playing entry is the filled one (the fisheye's CHECKED alone would move with the scroll).
pub fn show_queue(b: &mut Batch, s: &Screen, m: &Model) -> Result<(), LvError> {
    for i in 0..s.queue_count as usize {
        let on = i == m.queue_current as usize;
        list_fill(b, s.queue_rows[i], on)?;
        b.style(
            s.queue_rows[i],
            Prop::TextColor,
            0,
            if on { on_highlight() } else { foreground() },
        )?;
        if s.queue_artists[i] != ROOT {
            b.style(
                s.queue_artists[i],
                Prop::TextColor,
                0,
                if on { on_highlight() } else { muted() },
            )?;
        }
    }
    Ok(())
}

pub fn show_title(b: &mut Batch, s: &Screen, m: &Model) -> Result<(), LvError> {
    b.text(s.title, m.list_title())
}

/// True when `handle` is one of the screen's clickable rows.
pub fn row_at(s: &Screen, handle: u16) -> Option<usize> {
    s.rows
        .iter()
        .take(s.row_count as usize)
        .position(|r| r.0 == handle && handle != ROOT.0)
}

/// True when `handle` is one of the queue screen's rows.
pub fn queue_at(s: &Screen, handle: u16) -> Option<usize> {
    s.queue_rows
        .iter()
        .take(s.queue_count as usize)
        .position(|r| r.0 == handle && handle != ROOT.0)
}

/// The code of the search keyboard's key `handle`, or `None` when it is not a key.
pub fn key_at(s: &Screen, handle: u16) -> Option<u8> {
    s.keys
        .iter()
        .take(s.key_count as usize)
        .position(|k| k.0 == handle && handle != ROOT.0)
        .map(|i| s.key_codes[i])
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::boxed::Box;
    use wp2_core::lvcmd::{self, Table};

    struct Loader {
        t: Table,
        live_max: usize,
    }

    impl Loader {
        fn flush(&mut self, b: &mut Batch) -> Result<(), LvError> {
            if b.bytes().is_empty() {
                return Ok(());
            }
            // slots 0 (system), 1 (F24) and 2 (F36) are open
            if let Err(code) = lvcmd::validate(b.bytes(), &self.t, 0b1111) {
                let mut dump = String::new();
                for (i, r) in lvcmd::records(b.bytes()).enumerate() {
                    dump.push_str(&format!("REC{i} {:?}\n", r));
                }
                panic!("validate refused with {code:?}:\n{dump}");
            }
            for r in lvcmd::records(b.bytes()) {
                lvcmd::apply(&mut self.t, &r.unwrap());
            }
            let live = (1..=192u16).filter(|&h| self.t.class(h).is_some()).count();
            self.live_max = self.live_max.max(live);
            b.clear();
            Ok(())
        }
    }

    fn model() -> Model {
        let mut m = Model::new();
        m.connected = true;
        m.apply(
            &[
                b'M',
                b'1',
                b'C',
                5,
                1,
                KIND_SONGS,
                11,
                b'Q',
                b'u',
                b'i',
                b'c',
                b'k',
                b' ',
                b'p',
                b'i',
                b'c',
                b'k',
                b's',
                0x34,
                0x12,
                2,
                KIND_SONGS,
                12,
                b'L',
                b'i',
                b's',
                b't',
                b'e',
                b'n',
                b' ',
                b'a',
                b'g',
                b'a',
                b'i',
                b'n',
                0x45,
                0x23,
                3,
                KIND_FOLDER,
                9,
                b'D',
                b'o',
                b'w',
                b'n',
                b'l',
                b'o',
                b'a',
                b'd',
                b's',
                0x56,
                0x34,
                4,
                KIND_FOLDER,
                7,
                b'L',
                b'i',
                b'b',
                b'r',
                b'a',
                b'r',
                b'y',
                0x67,
                0x45,
                5,
                KIND_FOLDER,
                7,
                b'E',
                b'x',
                b'p',
                b'l',
                b'o',
                b'r',
                b'e',
                0x78,
                0x56,
            ],
            1,
        );
        m.push(3, "Downloads");
        let mut f = std::vec![b'M', b'1', b'B', 3, KIND_SONGS, 20, 15];
        f.extend_from_slice(b"Downloaded songs");
        m.apply(&f, 2);
        for start in [0u8, 2] {
            let mut f = std::vec![b'M', b'1', b'I', 3, start, 2];
            for k in 0..2u8 {
                let title = std::format!("Track number {}", start + k);
                f.push(title.len() as u8);
                f.extend_from_slice(title.as_bytes());
                f.push(11);
                f.extend_from_slice(b"Some Artist");
                f.extend_from_slice(&0x1234u16.to_le_bytes());
                f.push(NONE);
            }
            m.apply(&f, 3);
        }
        m.apply(&[b'M', b'1', b'E', 3, 4], 4);
        // a two-entry queue with the second one playing
        m.apply(&[b'M', b'1', b'Q', 2, 1], 5);
        let mut q = std::vec![b'M', b'1', b'J', 0, 2];
        for title in ["Queue song one", "Queue song two"] {
            q.push(title.len() as u8);
            q.extend_from_slice(title.as_bytes());
            q.push(6);
            q.extend_from_slice(b"Artist");
            q.extend_from_slice(&0x1234u16.to_le_bytes());
        }
        m.apply(&q, 6);
        m.now.title[..9].copy_from_slice(b"Song name");
        m.now.tlen = 9;
        m.now.artist[..11].copy_from_slice(b"Artist name");
        m.now.alen = 11;
        m.now.has = true;
        m.now.playing = true;
        m.now.pos = 40;
        m.now.colour = 0x1F3E;
        m
    }

    fn with_loader(f: impl FnOnce(&mut Batch, &mut Loader)) {
        let mut b = Batch::with_buf(Box::leak(Box::new([0; BUF])));
        fonts(&mut b).unwrap();
        let mut l = Loader {
            t: Table::new(),
            live_max: 0,
        };
        l.flush(&mut b).unwrap();
        f(&mut b, &mut l);
        std::println!("most live objects: {}", l.live_max);
        assert!(l.live_max < 190);
    }

    #[test]
    fn cover_expansion_preserves_interior_and_eq() {
        let mut pixels = [0; 68 * 68];
        for i in 0..48 * 48 {
            pixels[i] = i as u16;
        }
        expand(&mut pixels);
        assert_eq!(pixels[34 * 68 + 34], 24 * 48 + 24);
        assert_eq!(pixels[67 * 68], 47 * 48 + 4);
        assert_eq!(sample(&[0xffff; 68 * 68], 34), 0xffff);

        for eq in 0..8 {
            let layout = Layout {
                theme: 1,
                artwork: false,
                app_colors: true,
                source: 0,
            };
            let (saved, preset) = Layout::load(&layout.save(eq));
            assert_eq!((saved.theme, preset), (1, eq));
        }
    }

    #[test]
    fn previous_styles_preserve_eq_and_cover_preference() {
        for old in [0, 1, 2, 3, 32] {
            let (layout, eq) = Layout::load(&[b'G', old | (5 << 2)]);
            assert_eq!(eq, 5);
            assert_eq!(layout.artwork, old == 0 || old == 32);
            assert_eq!(layout.theme, 1);
            assert_eq!(layout.request(), 1);
        }
    }

    #[test]
    fn app_colors_are_independent_of_player_and_legacy_settings() {
        for flags in [0, 1, 2, 3, 32, 64, 128 | 64 | 1] {
            assert!(Layout::load(&[b'G', flags]).0.app_colors);
        }
        for app_colors in [false, true] {
            for theme in THEMES {
                for artwork in [false, true] {
                    let layout = Layout {
                        theme,
                        artwork,
                        app_colors,
                        source: 0,
                    };
                    let (loaded, eq) = Layout::load(&layout.save(7));
                    assert_eq!(
                        (loaded.app_colors, loaded.theme, loaded.artwork, eq),
                        (app_colors, theme, artwork, 7)
                    );
                }
            }
        }
    }

    #[test]
    fn disc_player_records_are_valid() {
        static PX: Artwork = [0xdefb; 68 * 68];
        let mut b = Batch::with_buf(Box::leak(Box::new([0; BUF])));
        fonts(&mut b).unwrap();
        let mut t = Table::new();
        for r in lvcmd::records(b.bytes()) {
            lvcmd::apply(&mut t, &r.unwrap());
        }
        b.clear();
        let m = model();
        let layout = Layout { theme: 4, artwork: true, app_colors: true, source: 0 };
        let mut partial = ROOT;
        let s = disc_player(
            &mut b,
            &mut |b| {
                if b.bytes().is_empty() {
                    return Ok(());
                }
                // Validate the whole chunk against the accumulated table (validate is pub on every SDK pin;
                // per-record check is not), then apply it.
                if let Err(e) = lvcmd::validate(b.bytes(), &t, 0b1111) {
                    let mut dump = String::new();
                    for (i, r) in lvcmd::records(b.bytes()).enumerate() {
                        dump.push_str(&format!("REC{i} {:?}\n", r));
                    }
                    panic!("chunk refused ({e:?}):\n{dump}");
                }
                for r in lvcmd::records(b.bytes()) {
                    lvcmd::apply(&mut t, &r.unwrap());
                }
                b.clear();
                Ok(())
            },
            &m,
            layout,
            [0; 4],
            0,
            [0; 5],
            Some(&PX),
            &mut partial,
        )
        .unwrap();
        assert_ne!(s.rail, ROOT);
    }

    #[test]
    fn disc_after_soft_player() {
        static PX: Artwork = [0xdefb; 68 * 68];
        with_loader(|b, l| {
            let m = model();
            let soft = Layout { theme: 1, artwork: true, app_colors: true, source: 0 };
            let s = controller(b, &mut |b| l.flush(b), &m, soft, [0; 4], 0, [0; 5], Some(&PX)).unwrap();
            l.flush(b).unwrap();
            leave(b, &s).unwrap();
            l.flush(b).unwrap();
            let disc = Layout { theme: 4, artwork: true, app_colors: true, source: 0 };
            let s2 = controller(b, &mut |b| l.flush(b), &m, disc, [0; 4], 0, [0; 5], Some(&PX)).unwrap();
            l.flush(b).unwrap();
            assert_ne!(s2.rail, ROOT);
            // The player's refresh writes the timeline: with no time labels it must not emit a record on ROOT.
            timeline(b, &s2, 33, 200).unwrap();
            timeline(b, &s2, 33, 0).unwrap();
            l.flush(b).unwrap();
            leave(b, &s2).unwrap();
            l.flush(b).unwrap();
        });
    }

    #[test]
    fn every_layout_roundtrips_and_fits() {
        static PX: Artwork = [0xdefb; 68 * 68];
        for n in 0..6 {
            let layout = Layout {
                theme: THEMES[n % 2],
                artwork: n >= 3,
                app_colors: n % 2 == 0,
                source: 0,
            };
            let bytes = layout.save(4);
            let (saved, eq) = Layout::load(&bytes);
            assert_eq!(saved.save(eq), bytes);
            with_loader(|b, l| {
                let m = model();
                let s = controller(
                    b,
                    &mut |b| l.flush(b),
                    &m,
                    layout,
                    [0; 4],
                    0,
                    [0; 5],
                    Some(&PX),
                )
                .unwrap();
                l.flush(b).unwrap();
                assert_ne!(s.rail, ROOT);
                assert_ne!(s.vol, ROOT);
                timeline(b, &s, 33, 200).unwrap();
                timeline(b, &s, 33, 0).unwrap();
                l.flush(b).unwrap();
                std::println!("theme {} artwork {}: {} live objects at most", layout.theme, layout.artwork, l.live_max);
                background(b, &mut |b| l.flush(b), &s, None, [0; 4], 0).unwrap();
                l.flush(b).unwrap();
                leave(b, &s).unwrap();
                l.flush(b).unwrap();
            });
        }
    }

    #[test]
    fn queue_lengths_fit_batch() {
        with_loader(|b, l| {
            let mut m = model();
            for n in 1..=MAX_ITEMS {
                m.apply(&[b'M', b'1', b'Q', n as u8, 0], 1);
                for index in 0..n {
                    let mut f = std::vec![b'M', b'1', b'J', index as u8, 1, 34];
                    f.extend_from_slice(&[b'T'; 34]);
                    f.push(20);
                    f.extend_from_slice(&[b'A'; 20]);
                    f.extend_from_slice(&[0, 0]);
                    m.apply(&f, 2);
                }
                assert_eq!(m.queue_count as usize, n);
                let page = queue(b, &mut |b| l.flush(b), &m)
                    .unwrap_or_else(|e| panic!("queue size {n}: {e:?}"));
                l.flush(b).unwrap();
                leave(b, &page).unwrap();
                l.flush(b).unwrap();
            }
        });
    }

    #[test]
    fn every_screen_validates_and_leaving_frees_it() {
        with_loader(|b, l| {
            theme(b).unwrap();
            let mut clock = [0u8; 5];
            let m = model();
            let _text = clock_text(9, 30, &mut clock);
            let mut s = home(b, &mut |b| l.flush(b)).unwrap();
            l.flush(b).unwrap();
            let first = s.page;
            for kind in [
                Kind::Browse,
                Kind::List,
                Kind::Controller,
                Kind::Queue,
                Kind::Volume,
                Kind::Search,
                Kind::Devices,
                Kind::Home,
                Kind::Style,
                Kind::Colors,
                Kind::Equalizer,
            ] {
                leave(b, &s).unwrap();
                l.flush(b).unwrap();
                s = match kind {
                    Kind::Equalizer => {
                        equalizer(b, &mut |b| l.flush(b), 4, [0, 9, 18, 8, 9]).unwrap()
                    }
                    Kind::Colors => {
                        colors_page(b, &mut |b| l.flush(b), Layout::load(&*b"O1").0).unwrap()
                    }
                    Kind::Style => {
                        style_page(b, &mut |b| l.flush(b), Layout::load(&*b"O1").0).unwrap()
                    }
                    Kind::Home => home(b, &mut |b| l.flush(b)).unwrap(),
                    Kind::Browse => browse(b, &mut |b| l.flush(b), &m).unwrap(),
                    Kind::List => list(b, &mut |b| l.flush(b), &m).unwrap(),
                    Kind::Controller => controller(
                        b,
                        &mut |b| l.flush(b),
                        &m,
                        Layout::load(&*b"O1").0,
                        [0; 4],
                        0,
                        [0; 5],
                        None,
                    )
                    .unwrap(),
                    Kind::Queue => queue(b, &mut |b| l.flush(b), &m).unwrap(),
                    Kind::Volume => volume(b, &mut |b| l.flush(b), 8, 2).unwrap(),
                    Kind::Search => search(b, &mut |b| l.flush(b), "song").unwrap(),
                    Kind::Devices => devices(b, &mut |b| l.flush(b), &m).unwrap(),
                };
                assert_eq!(s.page, first, "{kind:?} reuses the freed handles");
                l.flush(b).unwrap();
                // the runtime updates fit a batch too
                if kind == Kind::Controller {
                    show_now(b, &mut |batch| l.flush(batch), &s, &m, true).unwrap();
                    show_state(b, &s, false).unwrap();
                }
                if kind == Kind::Volume {
                    assert_ne!(s.volume, ROOT);
                    assert_ne!(s.back_btn, ROOT);
                    show_volume(b, &s, 9, "No phone media").unwrap();
                    show_volume(b, &s, 2, VOL_MSG).unwrap();
                }
                if kind == Kind::Search {
                    assert_eq!(s.key_count, 29);
                    show_query(b, &s, "a", 1).unwrap();
                    show_query(b, &s, "", 0).unwrap();
                }
                if kind == Kind::Queue {
                    show_queue(b, &s, &m).unwrap();
                }
                if kind == Kind::List {
                    show_title(b, &s, &m).unwrap();
                }
                l.flush(b).unwrap();
            }
        });
    }

    #[test]
    fn the_controller_has_no_rows_and_the_queue_has_a_back_pill() {
        let m = model();
        let mut b = Batch::with_buf(Box::leak(Box::new([0; BUF])));
        let mut flush = |batch: &mut Batch| {
            batch.clear();
            Ok(())
        };
        let s = controller(
            &mut b,
            &mut flush,
            &m,
            Layout::load(&*b"L1").0,
            [0; 4],
            0,
            [0; 5],
            None,
        )
        .unwrap();
        assert_eq!(s.row_count, 0);
        assert_eq!(s.queue_count, 0);
        assert_ne!(s.queue_btn, ROOT);
        assert_eq!(s.back_btn, ROOT);
        assert_eq!(s.volume, ROOT);
        let q = queue(&mut b, &mut flush, &m).unwrap();
        assert_eq!(q.kind, Kind::Queue);
        assert_eq!(q.queue_count, 2);
        assert_ne!(q.back_btn, ROOT);
    }

    #[test]
    fn rows_map_back_to_their_handles() {
        let m = model();
        let mut b = Batch::with_buf(Box::leak(Box::new([0; BUF])));
        let mut flush = |batch: &mut Batch| {
            batch.clear();
            Ok(())
        };
        let home_screen = home(&mut b, &mut flush).unwrap();
        assert_eq!(home_screen.row_count, 4);
        assert_eq!(row_at(&home_screen, home_screen.rows[0].0), Some(0));
        assert_eq!(row_at(&home_screen, home_screen.rows[2].0), Some(2));
        assert_ne!(home_screen.back_btn, ROOT);
        assert_eq!(row_at(&home_screen, ROOT.0), None);
        let search_screen = search(&mut b, &mut flush, "").unwrap();
        assert_eq!(search_screen.key_count, 29);
        assert_eq!(
            key_at(&search_screen, search_screen.keys[0].0),
            Some(16),
            "q is 16"
        );
        assert_eq!(
            key_at(&search_screen, search_screen.keys[1].0),
            Some(22),
            "w is 22"
        );
        // row two starts at `a` and row three at `z`, each with its letter's own code
        assert_eq!(
            key_at(&search_screen, search_screen.keys[12].0),
            Some(3),
            "d is 3"
        );
        assert_eq!(
            key_at(&search_screen, search_screen.keys[15].0),
            Some(7),
            "h is 7"
        );
        assert_eq!(
            key_at(&search_screen, search_screen.keys[19].0),
            Some(25),
            "z is 25"
        );
        assert_eq!(
            key_at(&search_screen, search_screen.keys[26].0),
            Some(KEY_DEL)
        );
        assert_eq!(
            key_at(&search_screen, search_screen.keys[28].0),
            Some(KEY_GO)
        );
        assert_ne!(search_screen.back_btn, ROOT);
        assert_eq!(key_at(&search_screen, ROOT.0), None);
        let list_screen = list(&mut b, &mut flush, &m).unwrap();
        assert_eq!(list_screen.row_count, 4);
        assert_eq!(row_at(&list_screen, list_screen.rows[3].0), Some(3));
        let browse_screen = browse(&mut b, &mut flush, &m).unwrap();
        assert_eq!(browse_screen.row_count, 5);
        assert_eq!(browse_screen.row_ids[0], NONE);
        let queue_screen = queue(&mut b, &mut flush, &m).unwrap();
        assert_eq!(
            queue_at(&queue_screen, queue_screen.queue_rows[1].0),
            Some(1)
        );
        assert_eq!(row_at(&queue_screen, queue_screen.queue_rows[1].0), None);
    }

    #[test]
    fn waiting_and_empty_lists_show_a_hint() {
        let mut m = Model::new();
        let mut b = Batch::with_buf(Box::leak(Box::new([0; BUF])));
        let mut flush = |batch: &mut Batch| {
            batch.clear();
            Ok(())
        };
        let s = browse(&mut b, &mut flush, &m).unwrap();
        assert_ne!(s.hint, ROOT);
        assert_eq!(s.row_count, 0);
        m.open(7, "Explore");
        let s = list(&mut b, &mut flush, &m).unwrap();
        assert_ne!(s.hint, ROOT);
        m.list_ready = true;
        m.list_code = 1;
        let s = list(&mut b, &mut flush, &m).unwrap();
        assert_ne!(s.hint, ROOT);
    }

    #[test]
    fn clock_and_initial_text() {
        let mut buf = [0u8; 5];
        assert_eq!(clock_text(7, 5, &mut buf), "07:05");
        assert_eq!(clock_text(23, 59, &mut buf), "23:59");
    }
}

// ---- The Disc player ------------------------------------------------------------------------------------------
// The reference's layout: the title and artist at the top, the progress ring around the play button, the skips beside
// it and two pills below. Its own constants and glyphs, so the two players above stay exactly as they are. Every
// control is solid, in the chosen colour (or the song's) at different saturations - no translucent plates.

/// The base colour of the player: the song's artwork colour when there is one, the app's accent otherwise.
fn disc_base(m: &Model, cover: Cover, primary: i32) -> u16 {
    if m.now.colour != 0 {
        m.now.colour
    } else if cover != [0; 4] {
        cover[1]
    } else {
        primary as u16
    }
}

/// Re-colours the Disc player's controls for the track now playing: the same fills the build used, from the
/// current song's colour. The app calls it whenever the track or the cover colours change.
pub fn disc_tint(b: &mut Batch, s: &Screen, m: &Model, cover: Cover) -> Result<(), LvError> {
    if s.mode != 4 || s.play == ROOT {
        return Ok(());
    }
    let primary = if s.primary != 0 { s.primary } else { highlight() };
    let base = disc_base(m, cover, primary);
    for (o, c) in [
        (s.prev, mix(base, 0xFFFF, 16)),
        (s.next, mix(base, 0xFFFF, 16)),
        (s.play, mix(base, 0xFFFF, 20)),
        (s.out_btn, mix(base, 0, 16)),
        (s.queue_btn, mix(base, 0, 16)),
    ] {
        if o != ROOT {
            b.style(o, Prop::BgColor, 0, c as i32)?;
        }
    }
    if s.ring != ROOT {
        b.style(s.ring, Prop::ArcColor, stock::INDICATOR, mix(base, 0xFFFF, 12) as i32)?;
    }
    if s.ring_track != ROOT {
        b.style(s.ring_track, Prop::ArcColor, 0, mix(base, 0, 14) as i32)?;
    }
    Ok(())
}

/// A round, solid button: `fill` at full opacity, pressing it a lighter touch.
fn disc_btn(b: &mut Batch, parent: Obj, size: i32, x: i16, y: i16, fill: i32) -> Result<Obj, LvError> {
    let btn = round_btn(b, parent, size, x, y, fill, 255)?;
    b.style(btn, Prop::BgColor, stock::PRESSED, WHITE as i32)?;
    b.style(btn, Prop::BgOpa, stock::PRESSED, 60)?;
    Ok(btn)
}

/// One small solid glyph piece on `parent`.
fn disc_stroke(b: &mut Batch, flush: Flush, parent: Obj, x: i16, y: i16, w: i32, h: i32, r: i32, ink: i32) -> Result<(), LvError> {
    room(b, flush)?;
    let o = b.create(Class::Obj, parent)?;
    b.size(o, w, h)?;
    b.align(o, Align::Center, x, y)?;
    b.style(o, Prop::BorderWidth, 0, 0)?;
    b.style(o, Prop::Radius, 0, r)?;
    b.style(o, Prop::BgColor, 0, ink)?;
    b.style(o, Prop::BgOpa, 0, 255)?;
    b.flags(o, &[], &[Flag::Clickable, Flag::Scrollable])
}

/// A headphones glyph: the band and its two ear cups.
fn disc_icon(b: &mut Batch, flush: Flush, parent: Obj, bm: &Bitmap, at: usize, x: i16, y: i16, bg: u16, fg: u16) -> Result<Obj, LvError> {
    room(b, flush)?;
    let img = b.image(parent)?;
    let n = bm.w as usize * bm.h as usize;
    let px = image_area(at, n);
    for (dst, src) in px.iter_mut().zip(bm.px.iter()) {
        let a = ((src >> 5) & 63) as u32;
        *dst = mix(bg, fg, a * 32 / 63 );
    }
    b.set_image(img, px, bm.w, bm.h)?;
    b.align(img, Align::Center, x, y)?;
    b.flags(img, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(img)
}

/// A real-alpha Material icon (RGB565+A8): the loader blends it over any background, so translucent
/// pills show no matte rectangle. No compositing buffer is needed.
fn disc_icon_a(
    b: &mut Batch,
    flush: Flush,
    parent: Obj,
    bm: &BitmapA,
    x: i16,
    y: i16,
) -> Result<Obj, LvError> {
    room(b, flush)?;
    let img = b.image(parent)?;
    b.set_image_alpha(img, bm.px, bm.w, bm.h)?;
    b.align(img, Align::Center, x, y)?;
    b.flags(img, &[], &[Flag::Clickable, Flag::Scrollable])?;
    Ok(img)
}

/// The Disc player: the reference's layout. It fills the same [Screen] fields as [`controller`], so the tap
/// handlers, [`show_now`], [`timeline`] and [`background`] work on it unchanged.
fn disc_player(
    b: &mut Batch,
    flush: Flush,
    m: &Model,
    layout: Layout,
    cover: Cover,
    palette_seed: u16,
    roles: [u16; 5],
    art: Option<&'static Artwork>,
    partial: &mut Obj,
) -> Result<Screen, LvError> {
    room(b, flush)?;
    let mut s = Screen {
        kind: Kind::Controller,
        palette_seed,
        mode: layout.theme,
        show_art: false,
        .. EMPTY
    };
    let body = page_black(b, ROOT)?;
    *partial = body;
    s.page = body;
    b.flags(body, &[Flag::Hidden], &[])?;
    // The same band backdrop as Soft Focus: the cover's gradient across the face.
    for (i, band) in s.bands.iter_mut().take(80).enumerate() {
        room(b, flush)?;
        *band = b.create(Class::Obj, body)?;
        b.style(*band, Prop::BorderWidth, 0, 0)?;
        let k = (i % 40) as i32;
        let start = k * 466 / 40;
        let len = (k + 1) * 466 / 40 - start;
        let (w, h, x, y) = if i < 40 {
            (470, len, -2, start)
        } else {
            (len, 470, start, -2)
        };
        b.size(*band, w, h)?;
        b.align(*band, Align::TopLeft, x as i16, y as i16)?;
        b.style(*band, Prop::Radius, 0, 2)?;
        b.style(*band, Prop::BgOpa, 0, if i < 40 { 255 } else { 104 })?;
        b.flags(*band, &[], &[Flag::Clickable, Flag::Scrollable])?;
    }
    flush(b)?;
    let themed = roles != [0; 5];
    let [surface, _play_ink, _side, _side_ink, text] = if themed {
        roles.map(i32::from)
    } else {
        [0, 0, WHITE, WHITE, WHITE]
    };
    let primary = if themed { highlight() } else { WHITE };
    s.primary = primary;
    let base = disc_base(m, cover, primary);
    b.style(body, Prop::BgColor, 0, surface)?;
    // The title and the artist at the top, under the loader's status bar.
    s.title = centred(b, body, D_TITLE_Y, s.title_width, TITLE_H, m.now.title(), text, Some(F36))?;
    (s.title_window, s.title_roll) =
        scroller(b, body, D_TITLE_Y, s.title_width, TITLE_H, m.now.title(), text, F36)?;
    s.artist = centred(b, body, D_ARTIST_Y, s.title_width, ARTIST_H, m.now.artist(), text, Some(F24))?;
    b.style(s.artist, Prop::TextOpa, 0, 255)?;
    b.long_mode(s.artist, LongMode::Scroll)?;
    flush(b)?;
    set_art(b, &mut s, art, m.now.title())?;

    room(b, flush)?;
    // The radial progress ring around the play button: a native Arc with a gap to the disc.
    // Two concentric arcs: the loader anchors an arc at its outer edge, so the uncompleted track gets its own,
    // slightly smaller circle. That keeps the two bands on one centreline; the played part is the clickable one.
    let track = b.create(Class::Arc, body)?;
    b.size(track, D_RING - 4, D_RING - 4)?;
    b.align(track, Align::Center, 0, D_DISC_Y)?;
    b.angles(track, 0, 360, 270)?;
    b.value(track, 100, false)?;
    b.style(track, Prop::ArcColor, 0, mix(0, 0xFFFF, 9) as i32)?;
    b.style(track, Prop::ArcOpa, 0, 255)?;
    b.style(track, Prop::ArcWidth, 0, 2 * D_RING_W)?;
    b.style(track, Prop::ArcRounded, 0, 1)?;
    // The track arc's own indicator (value 100) must not paint over the track.
    b.style(track, Prop::ArcOpa, stock::INDICATOR, 0)?;
    b.flags(track, &[], &[Flag::Clickable, Flag::Scrollable])?;
    s.ring_track = track;
    let ring = b.create(Class::Arc, body)?;
    b.size(ring, D_RING, D_RING)?;
    b.align(ring, Align::Center, 0, D_DISC_Y)?;
    b.angles(ring, 0, 360, 270)?;
    b.value(ring, m.now.pos.min(100) as i32, false)?;
    // The played part; the arc's own background ring stays invisible.
    b.style(ring, Prop::ArcOpa, 0, 0)?;
    b.style(ring, Prop::ArcColor, stock::INDICATOR, mix(base, 0xFFFF, 26) as i32)?;
    b.style(ring, Prop::ArcOpa, stock::INDICATOR, 255)?;
    b.style(ring, Prop::ArcWidth, stock::INDICATOR, 3 * D_RING_W)?;
    b.style(ring, Prop::ArcRounded, stock::INDICATOR, 1)?;
    b.style(ring, Prop::BgOpa, stock::KNOB, 0)?;
    b.flags(ring, &[], &[Flag::Clickable, Flag::Scrollable])?;
    b.events(ring, &[Ev::Pressed, Ev::ValueChanged, Ev::Released])?;
    s.rail = ring;
    s.ring = ring;
    s.progress = ring;

    // The skips: solid discs in the base colour, dark glyphs, far enough from the play button to read as their own.
    let side_fill = mix(base, 0xFFFF, 16) as i32;
    let ink = 0;
    s.prev = disc_btn(b, body, 104, -D_SIDE_X, D_DISC_Y, side_fill)?;
    b.size(s.prev, 96, 108)?;
    disc_icon(b, flush, s.prev, &bitmaps::SKIP_PREVIOUS, 3060, 0, 0, side_fill as u16, 0)?;
    s.next = disc_btn(b, body, 104, D_SIDE_X, D_DISC_Y, side_fill)?;
    b.size(s.next, 96, 108)?;
    disc_icon(b, flush, s.next, &bitmaps::SKIP_NEXT, 3544, 0, 0, side_fill as u16, 0)?;

    // The play button: a light disc of the same colour, its glyphs dark, sitting over the ring.
    room(b, flush)?;
    room(b, flush)?;
    let play_fill = mix(base, 0xFFFF, 19) as i32;
    s.play = round_btn(b, body, D_DISC, 0, D_DISC_Y, play_fill, 255)?;
    b.style(s.play, Prop::BgColor, stock::PRESSED, 0xFFFF)?;
    b.style(s.play, Prop::BgOpa, stock::PRESSED, 255)?;
    s.pause_icon = b.create(Class::Obj, s.play)?;
    b.size(s.pause_icon, 64, 72)?;
    b.align(s.pause_icon, Align::Center, 0, 0)?;
    for p in [
        Prop::BorderWidth,
        Prop::BgOpa,
        Prop::PadTop,
        Prop::PadBottom,
        Prop::PadLeft,
        Prop::PadRight,
    ] {
        b.style(s.pause_icon, p, 0, 0)?;
    }
    b.flags(s.pause_icon, &[], &[Flag::Clickable, Flag::Scrollable])?;
    for x in [-14, 14] {
        room(b, flush)?;
        let bar = b.create(Class::Obj, s.pause_icon)?;
        b.size(bar, 16, 52)?;
        b.align(bar, Align::Center, x, 0)?;
        b.style(bar, Prop::BorderWidth, 0, 0)?;
        b.style(bar, Prop::BgColor, 0, ink)?;
        b.style(bar, Prop::Radius, 0, 5)?;
        b.style(bar, Prop::BgOpa, 0, 255)?;
        b.flags(bar, &[], &[Flag::Clickable, Flag::Scrollable])?;
    }
    room(b, flush)?;
    s.play_icon = play_image(b, s.play, play_fill, ink)?;

    // The two bottom pills: translucent dark glass over the artwork, with real-alpha white Material
    // icons (RGB565+A8) so no matte rectangle shows through the glass.
    let pill_fill = mix(base, 0, 16);
    s.out_btn = round_btn(b, body, D_PILL_H, -D_PILL_X, D_BOTTOM_Y, pill_fill as i32, 150)?;
    b.size(s.out_btn, D_PILL_W, D_PILL_H)?;
    disc_icon_a(b, flush, s.out_btn, &bitmaps::alpha::HEADPHONES, 0, 0)?;
    s.queue_btn = round_btn(b, body, D_PILL_H, D_PILL_X, D_BOTTOM_Y, pill_fill as i32, 150)?;
    b.size(s.queue_btn, D_PILL_W, D_PILL_H)?;
    disc_icon_a(b, flush, s.queue_btn, &bitmaps::alpha::QUEUE_MUSIC, 0, 0)?;
    s.vol = s.out_btn;

    background(b, flush, &s, art, cover, theme_seed(m, layout.theme))?;
    let (sri, sti, sto) = seek_overlay(b, flush, body)?;
    s.seek_ring = sri;
    s.seek_time = sti;
    s.seek_total = sto;
    flush(b)?;
    b.knob(body)?;
    show_now(b, flush, &s, m, false)?;
    room(b, flush)?;
    b.flags(body, &[], &[Flag::Hidden])?;
    Ok(s)
}
