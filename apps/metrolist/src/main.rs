//! Metrolist Remote: browse and play your Metrolist (YouTube Music) library from the watch, and control the phone's
//! playback. The phone handles the account and media decoding; it can also stream audio to the watch speaker.
//! Browsing, playback controls and audio blocks use the app channel (`ANDROID_COMPANION.md`).
//!
//! Screens: the start screen (Controller, Metrolist), the player, the phone's queue, the root categories and one
//! node's folders or songs. The crown steps the phone's volume, as the volume screen's buttons do. Back is the app's own
//! (`own_back`): it walks the browse chain and leaves from the start screen; from the queue it returns to the player.
//! The app is also a watch page (`app_features!(PAGE)`): there it shows the player alone, and the watch keeps the
//! keys.
#![cfg_attr(
    any(target_os = "none", wp2_sim),
    no_main,
    cfg_attr(target_os = "none", no_std)
)]

#[cfg_attr(not(any(target_os = "none", wp2_sim)), allow(dead_code))]
mod audio;
#[cfg_attr(not(any(target_os = "none", wp2_sim)), allow(dead_code))]
mod model;
#[cfg_attr(not(any(target_os = "none", wp2_sim)), allow(dead_code))]
mod screens;

// The app's bitmap assets: bitmaps/*.png -> src/bitmaps.gen.rs, the Material icons its controls draw (bitmaps/README.md).
cmf_wp2_app::bitmaps!();

#[cfg(not(any(target_os = "none", wp2_sim)))]
fn main() {}

#[cfg(any(target_os = "none", wp2_sim))]
mod device {
    use crate::audio;
    use crate::model::*;
    use crate::screens::{self, Kind, Screen};
    use cmf_wp2_app::lv::{Batch, Lv, Prop, ROOT};
    use cmf_wp2_app::{
    Api, BUTTON, CROWN, LV, MESSAGE, MSG_MAX, PAUSE, RESUME, TOUCH_DOWN, TOUCH_MOVE, TOUCH_UP,
};

    // The loader reads images in place. This single event loop detaches the image
    // before writing row zero, and only attaches it after all 48 rows arrive.
    static mut ART: screens::Artwork = [0; 68 * 68];

    cmf_wp2_app::entry!(main);
    cmf_wp2_app::app_icon!();
    // A menu app, a page next to the watch face (the player alone) and a widget card with the phone's track: a long press
    // on the app's row in Apps offers "Add widget" / "Add page", and a tap on the card starts the app.
    cmf_wp2_app::app_features!(cmf_wp2_app::WIDGET | cmf_wp2_app::PAGE);

    /// The hello goes out again this soon while the phone has not answered; each try waits twice as long.
    const HELLO_MS: u32 = 600;
    const HELLO_MAX_MS: u32 = 3000;
    /// How long a browse may take before the watch asks again.
    const LIST_MS: u32 = 3000;
    /// How long the phone has to ack a play command before the watch says "no answer".
    const PLAY_ACK_MS: u32 = 10_000;
    /// How often the loop wakes when nothing is due (the clock, a late frame).
    const IDLE_MS: u32 = 5000;
    /// The marquee: 3 px every 60 ms, and a pause at each end so the start of the title can be read.
    const ROLL_MS: u32 = 60;
    const ROLL_PX: i16 = 3;
    const ROLL_HOLD_MS: u32 = 1400;
    /// A second back within this long is the same swipe delivered twice, not a second press.
    const BACK_GAP_MS: u32 = 250;
    /// How long after a speaker the loader closed the watch may try to open it again.
    const REOPEN_MS: u32 = 2000;
    /// Where the volume screen's slider starts (0..=VOL_STEPS), until the user moves it.
    const VOL_START: u8 = 50;
    /// The widget card's value: 39 bytes, the stub's limit.
    const WIDGET_VALUE: usize = 40;

    /// `text` in at most `buf.len() - 1` bytes, cut on a char boundary (a half character draws as nothing).
    fn fit(text: &str, buf: &mut [u8]) -> usize {
        let mut n = text.len().min(buf.len() - 1);
        while n > 0 && !text.is_char_boundary(n) {
            n -= 1;
        }
        buf[..n].copy_from_slice(&text.as_bytes()[..n]);
        n
    }

    static mut MODEL: Model = Model::new();

    fn after(now: u32, t: u32) -> bool {
        (now.wrapping_sub(t) as i32) >= 0
    }

    struct App {
        api: &'static Api,
        lv: Lv,
        b: Batch,
        s: Screen,
        m: &'static mut Model,
        /// The phone answered the last hello.
        heard: bool,
        tries: u8,
        next_hello: u32,
        list_deadline: u32,
        /// The play ack deadline while the watch shows "Playing...".
        play_pending: Option<u32>,
        /// The category version the browse page was built from.
        root_seen: u8,
        /// The title the label was last given. Writing it restarts the marquee, and the phone repeats the same title
        /// with every progress frame, so it is written only when it really changed.
        title_seen: [u8; TITLE_MAX],
        title_len: u8,
        /// The marquee: how far the title has slid, when it steps next, and whether it is resting at the start.
        roll_x: i16,
        roll_at: u32,
        roll_hold: bool,
        /// The `S` version the screen was last drawn from.
        last_now: u8,
        /// Back from the controller returns to the song list the song was tapped in, not to the start screen.
        back_to_list: bool,
        /// When the last back was handled, to drop a doubled `BUTTON` from one swipe.
        last_back: u32,
        /// The watch started the app as its page: the player alone, and the watch keeps the keys.
        on_page: bool,
        /// The `queue_version` the screen was last drawn from.
        queue_seen: u8,
        /// The `output_version` the "Play on" page was last drawn from.
        out_seen: u8,
        switch_until: Option<u32>,
        /// The phone's stream to this watch, when the watch is the output.
        aud: audio::Stream,
        /// The search screen's query, as typed on the app's own keyboard. Kept when the screen is left, so a second
        /// search starts from the last one.
        query: [u8; SEARCH_MAX],
        qlen: u8,
        caret: u8,
        last_turn: Option<u32>,
        primary: u16,
        palette_dirty: bool,
        speaker_deadline: u32,
        explicit_play: bool,
        palette_seed: u16,
        roles: [u16; 5],
        eq_save: Option<u32>,
        /// The volume screen's own track (0..=VOL_STEPS): a percentage of the phone's own volume, which the watch
        /// sets with `M1v` and reads back from the `S` frame.
        vol_level: u8,
        volume_until: Option<u32>,
        seek: Option<u8>,
        drag_until: Option<u32>,
        erase_at: Option<u32>,
        pending_pulse: Option<u32>,
        last_tick: Option<u32>,
        duration: u16,
        tint: u16,
        layout: screens::Layout,
        art_rows: u8,
        cover: screens::Cover,
        /// The widget card's last written value, so a NAND write happens only when the track really changed.
        widget_value: [u8; WIDGET_VALUE],
        widget_len: u8,
        /// Set by the start screen's Back arrow: the event loop leaves the app.
        quit: bool,
        /// When a speaker the loader closed may be opened again, so a failing open is not retried every tick.
        reopen_at: u32,
        /// The radial seek: the last finger angle and the swept angle, both in 1/65536 turns.
        seek_prev: i32,
        seek_turn: i32,
        seek_start: u8,
        seeking: bool,
    }

    impl App {
        fn now(&self) -> u32 {
            self.api.now()
        }

        fn send(&self, data: &[u8]) {
            self.api.send(data);
        }

        /// Replaces the screen by the one of `kind`, built from the model.
        fn go(&mut self, kind: Kind) {
            self.volume_until = None;
            self.switch_until = None;
            if self.eq_save.take().is_some() {
                self.save_settings();
            }
            self.seek = None;
            self.erase_at = None;
            self.last_turn = None;
            self.tint = screens::track_seed(self.m);
            let player = kind == Kind::Controller && self.m.connected;
            screens::apply_colors(self.layout, player, self.primary, self.roles);
            let _ = self
                .b
                .style(ROOT, Prop::TextColor, 0, screens::foreground());
            let mut qbuf = [0u8; SEARCH_MAX];
            let qn = self.qlen as usize;
            qbuf[..qn].copy_from_slice(&self.query[..qn]);
            let query = core::str::from_utf8(&qbuf[..qn]).unwrap_or("");
            let App {
                b,
                lv,
                s,
                m,
                vol_level,
                ..
            } = self;
            let vol = *vol_level;
            let eq = self.aud.eq;
            let gains = self.aud.settings();
            let aud = &mut self.aud;
            let mut flush = |b: &mut Batch| {
                if aud.waiting() {
                    aud.pump(self.api);
                }
                b.submit(lv)
            };
            // Finish deleting old images before reusing their pixel buffer.
            if screens::leave(b, s).and_then(|_| flush(b)).is_ok() {
                // The page is gone even if the next build fails: never keep a handle that may be reused.
                s.page = ROOT;
                s.title = ROOT;
                s.status = ROOT;
                s.hint = ROOT;
                s.back_btn = ROOT;
                s.queue_btn = ROOT;
                s.queue_count = 0;
                s.volume = ROOT;
                s.query = ROOT;
                s.out_btn = ROOT;
                s.key_count = 0;
            } else {
                return;
            }
            let built = match kind {
                Kind::Controller | Kind::Browse | Kind::List | Kind::Devices | Kind::Queue
                    if !m.connected =>
                {
                    screens::empty_view(
                        b,
                        &mut flush,
                        kind,
                        "Waiting for phone",
                        "Open Metrolist on your phone",
                        true,
                        !self.on_page || kind != Kind::Controller,
                    )
                }
                Kind::Home => screens::home(b, &mut flush),
                Kind::Controller => screens::controller(
                    b,
                    &mut flush,
                    m,
                    self.layout,
                    self.cover,
                    self.palette_seed,
                    self.roles,
                    if self.layout.request() != 0 && self.art_rows == 48 {
                        Some(unsafe { &*core::ptr::addr_of!(ART) })
                    } else {
                        None
                    },
                ),
                Kind::Equalizer => screens::equalizer(b, &mut flush, eq, gains),
                Kind::Colors => screens::colors_page(b, &mut flush, self.layout),
                Kind::Style => screens::style_page(b, &mut flush, self.layout),
                Kind::Queue => screens::queue(b, &mut flush, m),
                Kind::Volume => screens::volume(b, &mut flush, vol, eq),
                Kind::Browse => screens::browse(b, &mut flush, m),
                Kind::List => screens::list(b, &mut flush, m),
                Kind::Search => screens::search(b, &mut flush, query),
                Kind::Devices => screens::devices(b, &mut flush, m),
            };
            if let Ok(next) = built {
                *s = next;
            } else {
                b.clear();
                if let Ok(fallback) = screens::notice(b, &mut flush) {
                    *s = fallback;
                }
            }
            if s.kind == Kind::Controller {
                let _ = screens::timeline(b, s, m.now.pos, self.duration);
            }
            let _ = b.submit(lv);
            self.last_now = self.m.now_version;
            self.root_seen = self.m.root_version;
            self.out_seen = self.m.output_version;
            // The build wrote the title: remember it so the first refresh does not restart a marquee.
            let n = (self.m.now.tlen as usize).min(TITLE_MAX);
            self.title_seen = [0; TITLE_MAX];
            self.title_seen[..n].copy_from_slice(&self.m.now.title[..n]);
            self.title_len = n as u8;
            self.roll_reset();

            if kind == Kind::Search {
                self.draw_query();
            }
            self.widget();
        }

        /// The labels the phone can change without a rebuild.
        fn refresh(&mut self) {
            if self.s.kind != Kind::Controller || self.s.play == ROOT {
                return;
            }
            let alive = self.m.alive(self.now());
            let s = self.s;
            let m = &*self.m;
            let n = (m.now.tlen as usize).min(TITLE_MAX);
            let new_title =
                n != self.title_len as usize || self.title_seen[..n] != m.now.title[..n];
            let mut flush = |b: &mut Batch| b.submit(&self.lv);
            if self.seek.is_some() {
                return;
            }
            if self.tint != screens::track_seed(m) {
                self.tint = screens::track_seed(m);
                self.cover = [0; 4];
                if self.layout.theme != 1 {
                    let _ = screens::background(
                        &mut self.b,
                        &mut flush,
                        &s,
                        None,
                        self.cover,
                        screens::theme_seed(self.m, self.s.mode),
                    );
                    let _ = screens::disc_tint(&mut self.b, &s, m, self.cover);
                }
            }
            let _ = screens::show_now(&mut self.b, &mut flush, &s, m, false);
            let _ = screens::timeline(&mut self.b, &s, m.now.pos, self.duration);
            let artist = if alive {
                m.now.artist()
            } else {
                "Waiting for phone"
            };
            if self.volume_until.is_none() {
                let _ = self.b.text(s.artist, artist);
            }
            if new_title {
                let _ = screens::show_track(&mut self.b, &s, m.now.title());
            }
            let _ = self.b.submit(&self.lv);
            self.last_now = m.now_version;
            if new_title {
                self.title_seen[..n].copy_from_slice(&m.now.title[..n]);
                self.title_len = n as u8;
                self.roll_reset();
            }
        }

        // ---- the marquee ----

        /// Only the player's title can scroll, and only when it is wider than its box.
        fn rolling(&self) -> bool {
            self.s.play != ROOT
                && self.s.kind == Kind::Controller
                && screens::title_width(self.m.now.title()) > self.s.title_width
        }

        /// How far the title has to slide for its end to come into the box.
        fn roll_span(&self) -> i16 {
            (screens::title_width(self.m.now.title()) - self.s.title_width)
                .clamp(0, i16::MAX as i32) as i16
        }

        /// Back to the beginning, with the pause that lets it be read.
        fn roll_reset(&mut self) {
            self.roll_x = 0;
            self.roll_hold = true;
            self.roll_at = self.now().wrapping_add(ROLL_HOLD_MS);
        }

        /// One step: rest at the start, slide left a little, then start over once the whole title has gone by.
        fn roll_tick(&mut self) {
            if !self.rolling() {
                return;
            }
            let now = self.now();
            if !after(now, self.roll_at) {
                return;
            }
            if self.roll_hold {
                self.roll_hold = false;
            } else {
                self.roll_x = self.roll_x.saturating_add(ROLL_PX);
                if self.roll_x >= self.roll_span() {
                    self.roll_x = 0;
                    self.roll_hold = true;
                }
            }
            let s = self.s;
            let _ = screens::roll_to(&mut self.b, &s, self.roll_x);
            let _ = self.b.submit(&self.lv);
            self.roll_at = now.wrapping_add(if self.roll_hold {
                ROLL_HOLD_MS
            } else {
                ROLL_MS
            });
        }

        // ---- the phone ----

        fn request_art(&mut self) {
            let mode = self.layout.request();
            self.send(&[b'M', b'1', b'Y', mode]);
        }

        fn hello(&mut self) {
            self.send(&Model::hello_frame());
            self.request_art();
            self.heard = false;
            let gap = (HELLO_MS << self.tries.min(3)).min(HELLO_MAX_MS);
            self.tries = self.tries.saturating_add(1);
            self.next_hello = self.now().wrapping_add(gap);
        }

        fn hello_now(&mut self) {
            self.tries = 0;
            self.hello();
        }

        fn needs_phone(&self) -> bool {
            self.s.kind != Kind::Home
        }

        /// The queue is a screen of its own, with a Back pill: the phone's queue, asked for when it opens.
        fn enter_queue(&mut self) {
            self.go(Kind::Queue);
            self.ask_queue();
        }

        /// Opens the player. `from_list` keeps the song list as the way back, which is where a tap on a song was.
        fn enter_controller(&mut self, from_list: bool) {
            self.back_to_list = from_list && self.m.list_ready;
            self.go(Kind::Controller);
            if !self.m.alive(self.now()) {
                self.hello_now();
            } else if self.layout.request() != 0 && self.art_rows < 48 {
                self.request_art();
            }
        }

        /// Ask the phone for the queue; the screen is drawn again when it is complete (`queue_ready`).
        fn ask_queue(&mut self) {
            self.send(&Model::queue_frame());
        }

        /// Opens the "Play on" page and asks the phone where it can play: the phone's speaker, its earphones, a Cast
        /// device, the watch itself.
        fn enter_outputs(&mut self) {
            self.go(Kind::Devices);
            if !self.m.alive(self.now()) {
                self.hello_now();
            }
            let frame = Model::outputs_frame();
            self.send(&frame);
        }

        /// The streaming frames (`M1o`, `M1a`, `M1v`, `M1c`): the phone is using the watch as its speaker. True when
        /// the message was one of them, so the model is not asked to parse it.
        fn stream(&mut self, msg: &[u8]) -> bool {
            match msg[2] {
                STREAM_OPEN if msg.len() == 5 => {
                    self.reopen_at = self.now().wrapping_add(REOPEN_MS);
                    self.speaker_deadline = self.now().wrapping_add(4000);
                    self.aud.open(self.api, msg[3], msg[4] != 0);
                    self.aud.reserve(self.api);
                    if self.s.kind == Kind::Devices
                        && !self.m.playing_on_watch()
                        && self.switch_until.is_none()
                    {
                        self.switch_until = Some(self.now().wrapping_add(6000));
                        let _ = self.b.text(self.s.title, "Linking");
                        let _ = self.b.submit(&self.lv);
                    }
                    true
                }
                STREAM_BLOCK if msg.len() > 5 => {
                    let seq = u16::from_le_bytes([msg[3], msg[4]]);
                    self.speaker_deadline = self.now().wrapping_add(4000);
                    self.aud.block(self.api, seq, &msg[5..]);
                    true
                }
                STREAM_VOLUME if msg.len() == 4 => {
                    self.aud.set_volume(msg[3]);
                    self.vol_level = self.aud.volume();
                    if self.s.kind == Kind::Volume {
                        self.refresh_volume();
                    }
                    true
                }
                STREAM_STOP if msg.len() == 3 => {
                    self.reopen_at = self.now().wrapping_add(REOPEN_MS);
                    self.aud.stop(self.api);
                    true
                }
                // The title and the host's exciter amount: the stream is tuned on the phone, the watch plays it.
                STREAM_TITLE | STREAM_EXCITER => msg.len() > 3,
                _ => false,
            }
        }

        fn enter_browse(&mut self) {
            self.back_to_list = false;
            self.go(Kind::Browse);
            self.hello_now();
            let frame = Model::browse_frame(0);
            self.send(&frame);
        }

        /// The search screen: the keyboard owns its own screen, and the query is kept between visits.
        fn enter_search(&mut self) {
            self.back_to_list = false;
            self.go(Kind::Search);
            if !self.m.alive(self.now()) {
                self.hello_now();
            }
        }

        fn push_query(&mut self, c: u8) {
            let n = self.qlen as usize;
            if n >= SEARCH_MAX {
                return;
            }
            let pos = self.caret as usize;
            if c == b' '
                && (pos == 0
                    || self.query[pos - 1] == b' '
                    || self.query.get(pos) == Some(&b' ') && pos < n)
            {
                return;
            }
            self.query.copy_within(pos..n, pos + 1);
            self.query[pos] = c;
            self.caret += 1;
            self.qlen += 1;
        }

        /// Sends the typed query and shows the phone's answer as a list, exactly like a node the phone named: the
        /// five best matches, and a tap plays from that one (the phone queues the rest).
        fn submit_search(&mut self) {
            let n = self.qlen as usize;
            if n == 0 {
                return;
            }
            self.m.open(SEARCH_NODE, "Results");
            self.go(Kind::List);
            let frame = Model::search_frame(&self.query[..n]);
            self.send(&frame[..4 + n]);
            self.list_deadline = self.now().wrapping_add(LIST_MS);
            self.play_pending = None;
        }

        /// Opens `node` as a list and asks the phone for it. `push` remembers the way back.
        fn open_list(&mut self, node: u8, title: &str, push: bool) {
            if push {
                self.m.push(node, title);
            } else {
                self.m.open(node, title);
            }
            self.go(Kind::List);
            let frame = Model::browse_frame(node);
            self.send(&frame);
            self.list_deadline = self.now().wrapping_add(LIST_MS);
            self.play_pending = None;
        }

        fn clear_art(&mut self) {
            let visible = self.art_rows == 48 && self.s.kind == Kind::Controller;
            self.art_rows = 0;
            if visible {
                self.refresh_art();
            }
        }

        fn refresh_art(&mut self) {
            if self.s.play == ROOT {
                return;
            }
            let px: Option<&'static screens::Artwork> = if self.art_rows == 48 {
                Some(unsafe { &*core::ptr::addr_of!(ART) })
            } else {
                None
            };
            if matches!(self.layout.theme, 1 | 4) {
                let _ = screens::background(
                    &mut self.b,
                    &mut |b| b.submit(&self.lv),
                    &self.s,
                    px,
                    self.cover,
                    screens::theme_seed(self.m, self.s.mode),
                );
                let _ = screens::disc_tint(&mut self.b, &self.s, self.m, self.cover);
            }
            if self.layout.artwork {
                let _ = screens::set_art(&mut self.b, &mut self.s, px, self.m.now.title());
            }
            let _ = self.b.submit(&self.lv);
            self.roll_reset();
        }

        fn phone(&mut self, msg: &[u8]) {
            let now = self.now();
            if let [b'M', b'1', b'T', lo, hi, extra @ ..] = msg {
                self.duration = u16::from_le_bytes([*lo, *hi]);
                let old_cover = self.cover;
                if !matches!(extra.len(), 0 | 8) {
                    return;
                }
                self.cover = [0; 4];
                if extra.len() == 8 {
                    for (out, pair) in self.cover.iter_mut().zip(extra.chunks_exact(2)) {
                        *out = u16::from_le_bytes([pair[0], pair[1]]);
                    }
                }
                if self.s.kind == Kind::Controller {
                    if self.s.play != ROOT
                        && old_cover != self.cover
                        && matches!(self.layout.theme, 1 | 4)
                        && (self.layout.theme == 4 || self.art_rows != 48)
                    {
                        let _ = screens::background(
                            &mut self.b,
                            &mut |b| b.submit(&self.lv),
                            &self.s,
                            None,
                            self.cover,
                            screens::theme_seed(self.m, self.s.mode),
                        );
                        let _ = screens::disc_tint(&mut self.b, &self.s, self.m, self.cover);
                    }
                    let _ = screens::timeline(
                        &mut self.b,
                        &self.s,
                        self.seek.unwrap_or(self.m.now.pos),
                        self.duration,
                    );
                    let _ = self.b.submit(&self.lv);
                }
                return;
            }
            if msg.starts_with(b"M1") && msg.len() >= 3 && self.stream(msg) {
                self.m.last_rx = now;
                return;
            }
            if let [b'M', b'1', b'Z', row, data @ ..] = msg {
                if *row == 254 && data.len() == 10 {
                    let mut roles = [0u16; 5];
                    for (v, pair) in roles.iter_mut().zip(data.chunks_exact(2)) {
                        *v = u16::from_le_bytes([pair[0], pair[1]]);
                    }
                    if (roles != self.roles || self.primary != self.m.now.colour)
                        && roles[4] != 0
                        && self.m.now.colour != 0
                    {
                        self.roles = roles;
                        self.primary = self.m.now.colour;
                        self.palette_dirty = true;
                        if self.layout.source == 0
                            && matches!(self.s.kind, Kind::Home | Kind::Style)
                        {
                            self.go(self.s.kind);
                        }
                    }
                    return;
                }
                if *row == 255 && data.len() == 120 && self.layout.request() == 2 {
                    // Reuse the thumbnail storage. No image widget is attached in blur mode.
                    screens::decode_blur(unsafe { &mut *core::ptr::addr_of_mut!(ART) }, data);
                    self.art_rows = 48;
                    if self.s.kind == Kind::Controller {
                        self.refresh_art();
                    }
                    return;
                }
                if self.layout.request() == 0 || data.len() != 96 || *row >= 48 {
                    return;
                }
                if *row == 0 {
                    self.clear_art();
                }
                if *row != self.art_rows {
                    if self.art_rows != 0 && self.art_rows < 48 && *row > self.art_rows {
                        self.art_rows = 0;
                        self.request_art();
                    }
                    return;
                }
                let y = usize::from(*row);
                for (i, v) in data.chunks_exact(2).enumerate() {
                    unsafe {
                        ART[y * 48 + i] = u16::from_le_bytes([v[0], v[1]]);
                    }
                }
                self.art_rows += 1;
                if self.art_rows == 48 {
                    // The old image was detached before row zero.
                    unsafe {
                        screens::expand(&mut *core::ptr::addr_of_mut!(ART));
                    }
                    if self.s.kind == Kind::Controller {
                        self.refresh_art();
                    }
                }
                return;
            }
            if msg == b"M1!" {
                self.explicit_play = true;
                return;
            }
            if msg == b"M1Y" {
                self.request_art();
                return;
            }
            let previous = self.m.now;
            let was_connected = self.m.connected;
            let fx = self.m.apply(msg, now);
            if fx == Effect::default() {
                return;
            }
            if fx.now && !previous.playing && self.m.now.playing {
                self.reopen_at = now.wrapping_add(REOPEN_MS);
            }
            if fx.now
                && (previous.title() != self.m.now.title()
                    || previous.artist() != self.m.now.artist()
                    || previous.colour != self.m.now.colour)
            {
                self.clear_art();
            }
            self.heard = true;
            // Where the sound plays: the picker follows the phone's answer.
            if fx.outputs && self.s.kind == Kind::Devices {
                if self.m.output_version != self.out_seen {
                    self.go(Kind::Devices);
                } else if self.switch_until.take().is_some() {
                    let _ = self.b.text(self.s.title, "Play on");
                    let _ = self.b.submit(&self.lv);
                }
            }
            if fx.ack {
                // The play round trip finished: show what the phone did with the tap.
                self.play_pending = None;
                let text = match self.m.ack {
                    ACK_PLAYING => "Playing now",
                    ACK_REFUSED => "Refused",
                    _ => "Not switched",
                };
                let s = self.s;
                let _ = screens::show_status(&mut self.b, &s, text);
                let _ = self.b.submit(&self.lv);
                if self.m.ack == ACK_PLAYING {
                    if self.s.kind == Kind::Controller {
                        self.refresh();
                    } else if self.s.kind != Kind::Queue {
                        // A tap in the queue stays there: the phone sends the queue again with the new entry.
                        self.enter_controller(true);
                    }
                }
            }
            // Back from a phone restart or a reconnect: what the screen shows may be stale, ask again.
            if !was_connected && self.m.connected {
                if matches!(
                    self.s.kind,
                    Kind::Controller | Kind::Browse | Kind::List | Kind::Devices | Kind::Queue
                ) {
                    self.go(self.s.kind);
                }
                match self.s.kind {
                    Kind::Browse => {
                        let frame = Model::browse_frame(0);
                        self.send(&frame);
                    }
                    Kind::List => {
                        self.m.list_ready = false;
                        self.list_deadline = now.wrapping_add(LIST_MS);
                        let frame = Model::browse_frame(self.m.list_node);
                        self.send(&frame);
                    }
                    Kind::Queue => self.ask_queue(),
                    Kind::Devices => self.send(&Model::outputs_frame()),
                    _ => {}
                }
            }
            if fx.now && self.s.kind != Kind::Controller && self.tint != screens::track_seed(self.m)
            {
                self.cover = [0; 4];
                self.tint = screens::track_seed(self.m);
            }
            if fx.now && !self.aud.is_open() && self.volume_until.is_none() {
                self.vol_level = self.m.now.vol;
            }
            if fx.now && self.s.kind == Kind::Volume && self.drag_until.is_none() {
                self.refresh_volume();
            }
            if fx.now && self.s.kind == Kind::Controller {
                if self.m.now_version != self.last_now {
                    self.refresh();
                }
            }
            // The queue streams in frames: draw the screen once, when the phone has sent it all.
            if fx.queue
                && self.s.kind == Kind::Queue
                && self.m.queue_ready
                && self.m.queue_version != self.queue_seen
            {
                self.queue_seen = self.m.queue_version;
                self.go(Kind::Queue);
            }
            if fx.root && self.s.kind == Kind::Browse && self.m.root_version != self.root_seen {
                self.go(Kind::Browse);
            }
            if fx.now {
                self.widget();
            }
            if fx.list && self.s.kind == Kind::List {
                if fx.done {
                    self.go(Kind::List);
                } else if self.s.title != ROOT {
                    let s = self.s;
                    let _ = screens::show_title(&mut self.b, &s, self.m);
                    let _ = self.b.submit(&self.lv);
                }
            }
        }

        // ---- input ----

        /// True for the first `BUTTON` of a press: one swipe must never walk two screens.
        fn back_pressed(&mut self) -> bool {
            let now = self.now();
            if self.drag_until.is_some_and(|end| !after(now, end))
                || now.wrapping_sub(self.last_back) < BACK_GAP_MS
            {
                return false;
            }
            self.last_back = now;
            true
        }

        /// Back: up one node, to the start screen, or out of the app (true).
        fn back(&mut self) -> bool {
            match self.s.kind {
                Kind::Equalizer => {
                    self.go(Kind::Volume);
                    false
                }
                Kind::Colors => {
                    self.go(Kind::Style);
                    false
                }
                Kind::Style => {
                    self.go(Kind::Home);
                    false
                }
                Kind::Home => true,
                // The picker's own Back only returns to the player.
                Kind::Devices => {
                    self.go(Kind::Controller);
                    false
                }
                Kind::Controller => {
                    // A song tapped in a list returns there; the start screen is only the way back from its row.
                    // The watch's page has no start screen, so back there stays on the player.
                    if self.back_to_list {
                        self.go(Kind::List);
                    } else if !self.on_page {
                        self.go(Kind::Home);
                    }
                    false
                }
                Kind::Volume => {
                    self.go(Kind::Controller);
                    false
                }
                Kind::Queue => {
                    self.go(Kind::Controller);
                    false
                }
                Kind::Browse => {
                    self.go(Kind::Home);
                    false
                }
                Kind::Search => {
                    self.go(Kind::Home);
                    false
                }
                Kind::List => {
                    // The results are not a node in the browse chain: back returns to the keyboard, query intact.
                    if self.m.list_node == SEARCH_NODE {
                        self.go(Kind::Search);
                        return false;
                    }
                    match self.m.pop() {
                        Some(0) => {
                            self.go(Kind::Browse);
                            let frame = Model::browse_frame(0);
                            self.send(&frame);
                        }
                        Some(node) => {
                            self.go(Kind::List);
                            let frame = Model::browse_frame(node);
                            self.send(&frame);
                            self.list_deadline = self.now().wrapping_add(LIST_MS);
                        }
                        None => self.go(Kind::Home),
                    }
                    false
                }
            }
        }

        fn pulse(&mut self, ms: u32) {
            let now = self.now();
            // Only an accepted pulse starts the cooldown. Rapid changes
            // should feel like spaced ticks and never build a backlog.
            let volume = matches!(self.s.kind, Kind::Controller | Kind::Volume) && ms == 9;
            let gap = if volume {
                155
            } else if ms <= 10 {
                380
            } else {
                200
            };
            if self.last_tick.is_some_and(|t| now.wrapping_sub(t) < gap) {
                return;
            }
            self.last_tick = Some(now);
            self.pending_pulse = Some(if volume { 20 } else { 10 });
        }

        fn stop_touch(&mut self) {
            self.erase_at = None;
            self.seek = None;
            self.drag_until = None;
            self.pending_pulse = None;
        }

        fn erase(&mut self) {
            if self.caret == 0 {
                self.erase_at = None;
                return;
            }
            self.query.copy_within(
                self.caret as usize..self.qlen as usize,
                self.caret as usize - 1,
            );
            self.caret -= 1;
            self.qlen -= 1;
            self.draw_query();
        }

        fn draw_query(&mut self) {
            let text = core::str::from_utf8(&self.query[..self.qlen as usize]).unwrap_or("");
            let _ = screens::show_query(&mut self.b, &self.s, text, self.caret as usize);
            let _ = self.b.submit(&self.lv);
        }

        fn save_settings(&self) {
            let [a, b] = self.layout.save(self.aud.eq);
            let [lo, x, y, hi, z] = self.aud.custom;
            let mut pref = [0; 20];
            pref[..7].copy_from_slice(&[a, b, x, y, z, lo, hi]);
            pref[7..9].copy_from_slice(&self.primary.to_le_bytes());
            for (dst, c) in pref[9..].chunks_exact_mut(2).zip(self.roles) {
                dst.copy_from_slice(&c.to_le_bytes());
            }
            pref[19] = self.layout.source;
            self.api.save(&pref);
        }

        fn change_band(&mut self, i: usize, value: i16) {
            let mut gains = self.aud.settings();
            let step = value.clamp(0, 18) as u8;
            if gains[i] == step {
                return;
            }
            gains[i] = step;
            self.aud.custom = gains;
            let already_custom = self.aud.eq == 4;
            self.aud.set_eq(4);
            if already_custom && self.s.mode as usize == i {
                let _ = screens::update_band(&mut self.b, &self.s, i, step);
                let _ = self.b.submit(&self.lv);
            } else {
                self.update_eq();
            }
            self.eq_save = Some(self.now().wrapping_add(650));
        }

        fn update_eq(&mut self) {
            let _ = screens::update_eq(&mut self.b, &self.s, self.aud.eq, self.aud.settings());
            let _ = self.b.submit(&self.lv);
        }

        /// Finger down near the edge: start the radial seek (one turn of the finger = 30 s of playback).
        fn touch_down(&mut self, x: i16, y: i16) {
            if self.seeking
                || self.s.kind != Kind::Controller
                || self.s.play == ROOT
                || self.duration == 0
            {
                return;
            }
            let dx = x as i32 - 233;
            let dy = y as i32 - 233;
            if dx * dx + dy * dy < 180 * 180 {
                return;
            }
            if self.api.touch_moves(true) != 0 {
                return;
            }
            self.seeking = true;
            self.seek_prev = atan2_turns(dy, dx);
            self.seek_turn = 0;
            self.seek_start = self.m.now.pos;
            // The drag owns the screen: no back swipe under the finger, no clock over the ring.
            self.api.swipe_back(false);
            let _ = self.api.status_bar(false);
            self.seek_draw();
        }

        fn touch_move(&mut self, x: i16, y: i16) {
            if !self.seeking {
                return;
            }
            let a = atan2_turns(y as i32 - 233, x as i32 - 233);
            self.seek_turn += ((a - self.seek_prev + 32768) & 65535) - 32768;
            self.seek_prev = a;
            self.seek_draw();
        }

        fn touch_up(&mut self, _x: i16, _y: i16) {
            if !self.seeking {
                return;
            }
            self.seeking = false;
            self.seek_draw_done();
            let _ = self.api.touch_moves(false);
            self.api.swipe_back(true);
            let _ = self.api.status_bar(true);
            // A real rotation commits; the finger merely landing near the bezel does not.
            if self.seek_turn.abs() > 65536 / 24 {
                let seconds = self.seek_seconds();
                let pos = (seconds * 100 / self.duration.max(1) as i32) as u8;
                if pos != self.m.now.pos {
                    self.pulse(16);
                    self.m.now.pos = pos;
                    self.send(&[b'M', b'1', b'k', pos]);
                }
            }
            let _ = self.b.submit(&self.lv);
        }

        /// Abandons the drag without committing (a stock popup took the screen).
        fn seek_cancel(&mut self) {
            if !self.seeking {
                return;
            }
            self.seeking = false;
            self.seek_draw_done();
            let _ = self.api.touch_moves(false);
            self.api.swipe_back(true);
            let _ = self.api.status_bar(true);
        }

        /// The live seek position, in seconds, from the swept angle: one turn is 30 s.
        fn seek_seconds(&self) -> i32 {
            let total = self.duration as i32;
            (self.seek_start as i32 * total / 100 + self.seek_turn * 30 / 65536).clamp(0, total)
        }

        /// Reveals (or, after the drag, hides) the overlay for the current sweep.
        fn seek_draw(&mut self) {
            let s = self.s;
            if s.seek_ring == ROOT || self.duration == 0 {
                return;
            }
            let seconds = self.seek_seconds();
            let pos = (seconds * 100 / self.duration as i32) as u8;
            let _ = screens::seek_show(&mut self.b, &s, pos, seconds as u32, self.duration as u32);
            let _ = self.b.submit(&self.lv);
        }

        /// Hides the overlay after the drag ends.
        fn seek_draw_done(&mut self) {
            let s = self.s;
            let _ = screens::seek_hide(&mut self.b, &s);
        }

        fn tap(&mut self, handle: u16, code: i16, value: i16) {
            const PRESS: i16 = 1;
            const RELEASE: i16 = 8;
            if self.s.kind == Kind::Search
                && screens::key_at(&self.s, handle) == Some(screens::KEY_DEL)
            {
                if code == PRESS {
                    let changed = self.caret > 0;
                    self.erase_at = Some(self.now().wrapping_add(440));
                    self.erase();
                    if changed {
                        self.pulse(14);
                    }
                } else if code == RELEASE {
                    self.erase_at = None;
                }
                return;
            }
            let timeline = self.s.kind == Kind::Controller && handle == self.s.progress.0;
            if self.s.kind == Kind::Equalizer {
                if code == PRESS {
                    if let Some(i) = (0..5)
                        .find(|&i| self.s.rows[5 + i].0 == handle || self.s.values[i].0 == handle)
                    {
                        if self.s.mode != i as u8 {
                            self.s.mode = i as u8;
                            self.update_eq();
                            self.pulse(9);
                        }
                        return;
                    }
                }
                if let Some(i) = screens::row_at(&self.s, handle) {
                    if code == PRESS || code == screens::VALUE_CHANGED {
                        self.drag_until = Some(self.now().wrapping_add(3000));
                        if self.s.mode != i as u8 {
                            self.s.mode = i as u8;
                            self.update_eq();
                        }
                        if code == screens::VALUE_CHANGED {
                            self.change_band(i, value);
                        }
                    } else if code == RELEASE {
                        self.drag_until = Some(self.now().wrapping_add(240));
                        self.pulse(9);
                    }
                    return;
                }
            }
            if timeline || (self.s.kind == Kind::Volume && handle == self.s.volume.0) {
                // The loader can report swipe-back just after a slider's release.
                if code == PRESS || code == screens::VALUE_CHANGED {
                    self.drag_until = Some(self.now().wrapping_add(3000));
                } else if code == RELEASE {
                    self.drag_until = Some(self.now().wrapping_add(240));
                }
            }
            if timeline {
                match code {
                    PRESS => self.seek = Some(self.m.now.pos),
                    screens::VALUE_CHANGED => {
                        let pos = value.clamp(0, 100) as u8;
                        self.seek = Some(pos);
                        self.volume_until = None;
                        let _ = screens::timeline(&mut self.b, &self.s, pos, self.duration);
                        let _ = self.b.text(self.s.artist, self.m.now.artist());
                        let _ = self.b.submit(&self.lv);
                    }
                    RELEASE => {
                        if let Some(pos) = self.seek.take() {
                            if pos != self.m.now.pos {
                                self.pulse(16);
                                self.m.now.pos = pos;
                                self.send(&[b'M', b'1', b'k', pos]);
                            }
                        }
                    }
                    _ => {}
                }
                return;
            }
            if code == screens::VALUE_CHANGED {
                // The volume screen's slider: each step is one percent of the phone's own volume, over the app
                // channel (the loader's media keys need a stock phone media link this fork does not have).
                if self.s.kind == Kind::Volume && handle == self.s.volume.0 {
                    self.apply_volume(value as i32);
                }
                return;
            }
            if code != screens::CLICKED {
                return;
            }
            if self.s.kind == Kind::Controller
                && [self.s.prev, self.s.play, self.s.next]
                    .iter()
                    .any(|h| h.0 == handle)
            {
                self.pulse(14);
            }
            if self.s.kind == Kind::Controller && handle == self.s.out_btn.0 {
                self.enter_outputs();
                return;
            }
            if handle == self.s.back_btn.0
                && self.s.back_btn != ROOT
                && matches!(self.s.kind, Kind::Controller | Kind::Browse | Kind::List)
            {
                self.back();
                return;
            }
            if self.s.kind == Kind::Devices {
                // Back only goes back; a row asks the phone for the sound on that device.
                if handle == self.s.back_btn.0 {
                    self.go(Kind::Controller);
                } else if let Some(i) = screens::row_at(&self.s, handle) {
                    let id = self.s.row_ids[i];
                    if id != NONE && id == self.m.output_sel {
                        // The selected device again: the volume panel for it.
                        self.go(Kind::Volume);
                        self.pulse(12);
                    } else if id != NONE && id != self.m.output_sel && self.switch_until.is_none() {
                        self.switch_until = Some(self.now().wrapping_add(6000));
                        let _ = self.b.text(self.s.title, "Linking");
                        let _ = self.b.submit(&self.lv);
                        self.pulse(15);
                        let frame = Model::select_output_frame(id);
                        self.send(&frame);
                    }
                }
                return;
            }
            match self.s.kind {
                // The picker is handled before this match: its rows and its Back button.
                Kind::Equalizer => {
                    if handle == self.s.back_btn.0 {
                        self.go(Kind::Volume);
                    } else if handle == self.s.next.0 {
                        self.aud.set_eq((self.aud.eq + 1) % 8);
                        self.save_settings();
                        self.update_eq();
                        self.pulse(12);
                    }
                }
                Kind::Devices => {}
                Kind::Colors => {
                    if let Some(i) = screens::row_at(&self.s, handle) {
                        self.layout.source = screens::valid_source(i as u8);
                        self.save_settings();
                        self.pulse(12);
                        self.go(Kind::Style);
                    } else if handle == self.s.back_btn.0 {
                        self.go(Kind::Style);
                    }
                }
                Kind::Style => {
                    if let Some(i) = screens::row_at(&self.s, handle) {
                        let old = self.layout.request();
                        match i {
                            // The settings list: the two styles, then Artwork, Material You colors, Color.
                            2 => self.layout.artwork = !self.layout.artwork,
                            3 => self.layout.app_colors = !self.layout.app_colors,
                            4 => {
                                self.go(Kind::Colors);
                                self.pulse(12);
                                return;
                            }
                            _ if self.layout.theme == screens::THEMES[i] => return,
                            _ => self.layout.theme = screens::THEMES[i],
                        }
                        if old != self.layout.request() {
                            self.clear_art();
                            self.request_art();
                        }
                        self.save_settings();
                        self.go(Kind::Style);
                        self.pulse(12);
                    } else if handle == self.s.back_btn.0 {
                        self.go(Kind::Home);
                    }
                }
                Kind::Home => {
                    if handle == self.s.back_btn.0 {
                        // The start screen's arrow leaves the app.
                        self.quit = true;
                        return;
                    }
                    match screens::row_at(&self.s, handle) {
                        Some(0) => self.enter_controller(false),
                        Some(1) => self.enter_search(),
                        Some(2) => self.enter_browse(),
                        Some(3) => self.go(Kind::Style),
                        _ => {}
                    }
                }
                Kind::Browse => {
                    let Some(i) = screens::row_at(&self.s, handle) else {
                        return;
                    };
                    if i >= self.m.root_count as usize {
                        return;
                    }
                    let cat = self.m.root[i];
                    if cat.id == NONE {
                        return;
                    }
                    let mut name = [0u8; NAME_MAX];
                    let len = (cat.nlen as usize).min(NAME_MAX);
                    name[..len].copy_from_slice(&cat.name[..len]);
                    let title = core::str::from_utf8(&name[..len]).unwrap_or(ROOT_TITLE);
                    self.open_list(cat.id, title, true);
                }
                Kind::List => {
                    let Some(i) = screens::row_at(&self.s, handle) else {
                        return;
                    };
                    if i >= self.m.item_count as usize {
                        return;
                    }
                    let item = self.m.items[i];
                    if item.is_folder() {
                        let mut name = [0u8; TITLE_MAX];
                        let len = (item.tlen as usize).min(TITLE_MAX);
                        name[..len].copy_from_slice(&item.title[..len]);
                        let title = core::str::from_utf8(&name[..len]).unwrap_or("Folder");
                        self.open_list(item.id, title, true);
                    } else {
                        let frame = Model::play_frame(self.m.list_node, i as u8);
                        self.send(&frame);
                        // Stay on the list and show the round trip: the phone acks once the song really plays.
                        self.play_pending = Some(self.now().wrapping_add(PLAY_ACK_MS));
                        let s = self.s;
                        let _ = screens::show_status(&mut self.b, &s, "Playing...");
                        let _ = self.b.submit(&self.lv);
                    }
                }
                Kind::Controller => {
                    if handle == self.s.prev.0 {
                        self.send(&Model::transport_frame(CMD_PREV));
                    } else if handle == self.s.play.0 {
                        if self.explicit_play {
                            self.send(&[b'M', b'1', b'=', u8::from(!self.m.now.playing)]);
                        } else {
                            self.send(&Model::transport_frame(CMD_TOGGLE));
                        }
                    } else if handle == self.s.next.0 {
                        self.send(&Model::transport_frame(CMD_NEXT));
                    } else if handle == self.s.vol.0 {
                        if self.aud.is_open() {
                            self.vol_level = self.aud.volume();
                        }
                        self.go(Kind::Volume);
                    } else if handle == self.s.queue_btn.0 {
                        self.enter_queue();
                    }
                }
                Kind::Queue => {
                    // The Back pill only goes back; the rows play that queue position in the same queue.
                    if handle == self.s.back_btn.0 {
                        self.go(Kind::Controller);
                        return;
                    }
                    if self.s.next != ROOT && handle == self.s.next.0 {
                        self.enter_browse();
                        return;
                    }
                    let Some(i) = screens::queue_at(&self.s, handle) else {
                        return;
                    };
                    self.m.queue_current = i as u8;
                    self.send(&Model::queue_play_frame(i as u8));
                    let s = self.s;
                    let _ = screens::show_queue(&mut self.b, &s, self.m);
                    let _ = self.b.submit(&self.lv);
                }
                Kind::Volume => {
                    if handle == self.s.rows[0].0 {
                        self.go(Kind::Equalizer);
                        self.pulse(12);
                        return;
                    }
                    if handle == self.s.prev.0 || handle == self.s.next.0 {
                        self.volume_step(handle == self.s.next.0, true);
                        return;
                    }
                    if handle == self.s.back_btn.0 {
                        self.go(Kind::Controller);
                    }
                }
                Kind::Search => {
                    if handle == self.s.back_btn.0 {
                        self.go(Kind::Home);
                        return;
                    }
                    let Some(code) = screens::key_at(&self.s, handle) else {
                        return;
                    };
                    let old_len = self.qlen;
                    match code {
                        screens::KEY_GO => {
                            self.submit_search();
                            return;
                        }
                        screens::KEY_SPACE => self.push_query(b' '),
                        letter if letter < 26 => self.push_query(b'a' + letter),
                        _ => return,
                    }
                    self.draw_query();
                    if self.qlen != old_len {
                        self.pulse(14);
                    }
                }
            }
        }

        // ---- the phone's volume ----

        /// Moves the phone's player volume to step `level` of the app's track. The frame is the fork's own (`M1v`):
        /// the phone applies it to its player, which is what the user hears. The loader's media keys are only for the
        /// stock phone media link, which this phone does not have (`-19`, "No phone media").
        fn apply_volume(&mut self, level: i32) {
            let target = level.clamp(0, screens::VOL_STEPS) as u8;
            if target == self.vol_level {
                return;
            }
            self.vol_level = target;
            let percent = target;
            let frame = if self.aud.is_open() {
                // The watch is the speaker: the stream's own level, applied where the samples are made.
                self.aud.set_volume(percent);
                Model::watch_volume_frame(percent)
            } else {
                Model::volume_frame(percent)
            };
            self.send(&frame);
            self.refresh_volume();
        }

        fn refresh_volume(&mut self) {
            if self.s.kind == Kind::Controller {
                self.volume_until = Some(self.now().wrapping_add(1200));
                let _ = screens::level_text(&mut self.b, self.s.artist, self.vol_level);
                let _ = self.b.submit(&self.lv);
                return;
            }
            if self.s.kind != Kind::Volume {
                return;
            }
            let s = self.s;
            let _ = screens::show_volume(&mut self.b, &s, self.vol_level, screens::VOL_MSG);
            let _ = self.b.submit(&self.lv);
        }

        // Discard repeated detents within a short window. Never queue delayed changes.
        fn crown(&mut self, delta: i16) {
            if delta == 0 {
                return;
            }
            let now = self.now();
            if self.s.kind == Kind::Equalizer {
                if self.last_turn.is_some_and(|t| now.wrapping_sub(t) < 145) {
                    return;
                }
                self.last_turn = Some(now);
                let i = self.s.mode as usize;
                self.change_band(i, self.aud.settings()[i] as i16 + delta.signum());
                return;
            }
            let search = self.s.kind == Kind::Search;
            if self
                .last_turn
                .is_some_and(|t| now.wrapping_sub(t) < if search { 55 } else { 120 })
            {
                return;
            }
            if search {
                if self.erase_at.is_some() {
                    return;
                }
                let pos = (self.caret as i16 + delta.signum()).clamp(0, self.qlen as i16) as u8;
                if pos != self.caret {
                    self.last_turn = Some(now);
                    self.caret = pos;
                    self.pulse(9);
                    self.draw_query();
                }
                return;
            }
            if !matches!(self.s.kind, Kind::Controller | Kind::Volume)
                || self.s.kind == Kind::Controller && self.s.play == ROOT
                || self.seek.is_some()
                || self.drag_until.is_some()
            {
                return;
            }
            self.last_turn = Some(now);
            if self.aud.is_open() {
                self.vol_level = self.aud.volume();
            }
            self.volume_step(delta > 0, false);
        }

        fn volume_step(&mut self, up: bool, button: bool) {
            let before = self.vol_level;
            self.apply_volume(i32::from(before) + if up { 5 } else { -5 });
            if before == self.vol_level {
                return;
            }
            if button {
                self.pulse(14);
            } else {
                self.pulse(9);
            }
        }

        // ---- the widget card ----

        /// The card left of the watch face shows the track the phone plays (its tap starts the app). The stub draws it
        /// from a record the app writes to NAND, so it is written only when the text changed, never per frame.
        fn widget(&mut self) {
            // The face preloads pages even when hidden. A waiting page has no track to persist.
            if self.on_page && !self.m.connected {
                return;
            }
            let mut buf = [0u8; WIDGET_VALUE];
            let text = if !self.m.connected {
                "Waiting for phone"
            } else if self.m.now.has {
                self.m.now.title()
            } else {
                "Nothing playing"
            };
            let n = fit(text, &mut buf);
            if n == self.widget_len as usize && self.widget_value[..n] == buf[..n] {
                return;
            }
            let _ = self
                .api
                .widget("Metrolist", core::str::from_utf8(&buf[..n]).unwrap_or(""));
            self.widget_value = [0; WIDGET_VALUE];
            self.widget_value[..n].copy_from_slice(&buf[..n]);
            self.widget_len = n as u8;
        }

        // ---- timers ----

        fn tick(&mut self) {
            let now = self.now();
            if self.eq_save.is_some_and(|end| after(now, end)) {
                self.eq_save = None;
                self.save_settings();
            }
            if self.switch_until.is_some_and(|end| after(now, end)) {
                self.switch_until = None;
                let _ = self.b.text(self.s.title, "Play on");
                let _ = self.b.submit(&self.lv);
                self.send(&Model::outputs_frame());
            }
            self.aud.pump(self.api);
            if self.erase_at.is_some_and(|end| after(now, end)) {
                self.erase_at = Some(now.wrapping_add(110));
                self.erase();
            }
            if self.drag_until.is_some_and(|end| after(now, end)) {
                self.drag_until = None;
                if self.seek.take().is_some() {
                    self.refresh();
                }
            }
            if self.volume_until.is_some_and(|end| after(now, end)) {
                self.volume_until = None;
                self.refresh();
            }
            // A paused song has nothing to send: opening the speaker for it would only keep the panel lit and the
            // link busy with frames that carry no sound.
            if self.aud.is_open() && after(now, self.speaker_deadline) {
                self.aud.stop(self.api);
            }
            if !self.aud.is_open()
                && self.m.alive(now)
                && self.m.playing_on_watch()
                && self.m.now.playing
                && after(now, self.reopen_at)
            {
                // The phone still thinks the watch is the output but the loader closed the speaker (a pause, a call,
                // the panel going dark). Ask for it again instead of leaving the song silent for good.
                self.reopen_at = now.wrapping_add(REOPEN_MS);
                self.resume_stream();
            }
            if self.m.connected && !self.m.alive(now) {
                self.aud.stop(self.api);
                self.explicit_play = false;
                self.m.mark_disconnected();
                if matches!(
                    self.s.kind,
                    Kind::Controller | Kind::Browse | Kind::List | Kind::Devices | Kind::Queue
                ) {
                    self.go(self.s.kind);
                }
                self.heard = false;
            }
            if !self.heard && self.needs_phone() && after(now, self.next_hello) {
                self.hello();
            }
            if self.s.kind == Kind::List && !self.m.list_ready && after(now, self.list_deadline) {
                // A search is not a node: ask again with what is in the query box instead of browsing node 250.
                let n = self.qlen as usize;
                if self.m.list_node == SEARCH_NODE && n > 0 {
                    let frame = Model::search_frame(&self.query[..n]);
                    self.send(&frame[..4 + n]);
                } else {
                    let frame = Model::browse_frame(self.m.list_node);
                    self.send(&frame);
                }
                self.list_deadline = now.wrapping_add(LIST_MS);
            }
            if let Some(deadline) = self.play_pending {
                if after(now, deadline) {
                    self.play_pending = None;
                    let s = self.s;
                    let _ = screens::show_status(&mut self.b, &s, "No answer");
                    let _ = self.b.submit(&self.lv);
                }
            }
            if !self.aud.is_open() {
                self.roll_tick();
            }
        }

        /// Back on a stream: the pause closed the loader's speaker, so the phone has to open it again.
        fn resume_stream(&mut self) {
            if self.m.playing_on_watch() && self.m.now.playing && !self.aud.is_open() {
                self.send(b"M1r");
            }
        }

        /// The app is leaving: never leave the phone sending blocks to a speaker that is gone.
        fn leaving(&mut self) {
            self.stop_touch();
            self.send(&Model::stream_leave_frame());
            self.aud.stop(self.api);
            self.switch_until = None;
            self.pending_pulse = None;
            if self.eq_save.take().is_some() || self.palette_dirty {
                self.save_settings();
                self.palette_dirty = false;
            }
        }

        fn wait(&self) -> u32 {
            let now = self.now();
            let mut w = IDLE_MS;
            for end in [self.erase_at, self.drag_until, self.eq_save]
                .into_iter()
                .flatten()
            {
                w = w.min((end.wrapping_sub(now) as i32).max(0) as u32);
            }
            if self.volume_until.is_some() {
                w = w.min(100);
            }
            if self.aud.is_open() {
                // The loader drains a 30 ms block every 30 ms and the ring has to hand it the next one: a block that
                // is handed over late is a gap in the sound. With nothing waiting, the next block is a message and
                // wakes the loop by itself.
                w = w.min(if self.aud.waiting() {
                    audio::PUMP_MS
                } else {
                    (self.speaker_deadline.wrapping_sub(now) as i32).max(0) as u32
                });
            }
            if !self.heard && self.needs_phone() {
                w = w.min((self.next_hello.wrapping_sub(now) as i32).max(0) as u32);
            }
            if self.s.kind == Kind::List && !self.m.list_ready {
                w = w.min((self.list_deadline.wrapping_sub(now) as i32).max(0) as u32);
            }
            if self.play_pending.is_some() {
                w = w.min(1000);
            }
            if self.rolling() && !self.aud.is_open() {
                w = w.min((self.roll_at.wrapping_sub(now) as i32).max(0) as u32);
            }
            w
        }
    }

    /// True on RESUME, false on BUTTON. A page never exits itself, so there a BUTTON keeps waiting.
    fn paused(api: &Api, page: bool) -> bool {
        loop {
            match api.event(u32::MAX).map(|e| e.kind) {
                Some(RESUME) => return true,
                Some(BUTTON) if !page => return false,
                _ => {}
            }
        }
    }

    /// atan2 as a fraction of a full turn, in 1/65536 units (0..65535). `y` is down, so a clockwise sweep grows.
    fn atan2_turns(y: i32, x: i32) -> i32 {
        if x == 0 && y == 0 {
            return 0;
        }
        let (mut x, mut y) = (x, y);
        let neg_y = y < 0;
        if neg_y {
            y = -y;
        }
        let mut flip_x = false;
        if x < 0 {
            x = -x;
            flip_x = true;
        }
        let mut swap = false;
        if x < y {
            core::mem::swap(&mut x, &mut y);
            swap = true;
        }
        // CORDIC vectoring: atan(y/x) with the angles in 1/65536-turn units (45 deg is 8192).
        const T: [i32; 12] = [8192, 4836, 2555, 1297, 651, 326, 163, 81, 41, 20, 10, 5];
        let (mut xi, mut yi) = (x << 9, y << 9);
        let mut angle = 0i32;
        for i in 0..12 {
            if yi > 0 {
                let nx = xi + (yi >> i);
                let ny = yi - (xi >> i);
                xi = nx;
                yi = ny;
                angle += T[i];
            } else {
                let nx = xi - (yi >> i);
                let ny = yi + (xi >> i);
                xi = nx;
                yi = ny;
                angle -= T[i];
            }
        }
        if swap {
            angle = 16384 - angle;
        }
        if flip_x {
            angle = 32768 - angle;
        }
        if neg_y {
            angle = -angle;
        }
        ((angle % 65536) + 65536) % 65536
    }

    // Reuse the unused tail of the thumbnail during expansion. BLIT copies synchronously.
    fn main(api: &'static Api) -> i32 {
        let Some(lv) = api.lv() else { return -95 };
        let Some(b) = Batch::new() else { return -1 };
        // Back walks the browse chain and leaves from the start screen: the app owns it.
        api.own_back(true);
        let m = unsafe { &mut *core::ptr::addr_of_mut!(MODEL) };
        let mut pref = [0; 20];
        let n = api.load(&mut pref);
        let (mut layout, eq) = screens::Layout::load(&[pref[0], pref[1]]);
        if n == 20 && pref[0] == b'G' {
            layout.source = screens::valid_source(pref[19]);
        }
        let mut roles = [0; 5];
        let mut primary = 0;
        if matches!(n, 19 | 20) && pref[0] == b'G' {
            primary = u16::from_le_bytes([pref[7], pref[8]]);
            for (c, src) in roles.iter_mut().zip(pref[9..].chunks_exact(2)) {
                *c = u16::from_le_bytes([src[0], src[1]]);
            }
            screens::set_colors(primary, roles);
        }
        let mut app = App {
            api,
            lv,
            b,
            s: Screen::empty(),
            m,
            heard: false,
            tries: 0,
            next_hello: 0,
            list_deadline: 0,
            play_pending: None,
            root_seen: 0,
            title_seen: [0; TITLE_MAX],
            title_len: 0,
            roll_x: 0,
            roll_at: 0,
            roll_hold: true,
            last_now: 0,
            back_to_list: false,
            last_back: 0,
            on_page: api.on_page(),
            queue_seen: 0,
            out_seen: 0,
            switch_until: None,
            aud: audio::Stream::new(),
            query: [0; SEARCH_MAX],
            qlen: 0,
            caret: 0,
            last_turn: None,
            primary,
            roles,
            palette_dirty: false,
            speaker_deadline: 0,
            explicit_play: false,
            palette_seed: api.now().wrapping_mul(25173) as u16,
            eq_save: None,
            vol_level: VOL_START,
            volume_until: None,
            seek: None,
            drag_until: None,
            erase_at: None,
            pending_pulse: None,
            last_tick: None,
            duration: 0,
            tint: 0,
            layout,
            art_rows: 0,
            cover: [0; 4],
            widget_value: [0; WIDGET_VALUE],
            widget_len: 0,
            quit: false,
            reopen_at: 0,
            seek_prev: 0,
            seek_turn: 0,
            seek_start: 0,
            seeking: false,
        };
        if matches!(n, 5 | 7 | 19 | 20) && pref[0] == b'G' && pref[2..7].iter().all(|&g| g <= 18) {
            app.aud.custom = [
                if n >= 7 { pref[5] } else { 9 },
                pref[2],
                pref[3],
                if n >= 7 { pref[6] } else { 9 },
                pref[4],
            ];
        }
        app.aud.set_eq(eq);
        if screens::fonts(&mut app.b)
            .and_then(|_| app.b.submit(&app.lv))
            .is_err()
        {
            return 1;
        }
        if screens::theme(&mut app.b).is_err() {
            return 2;
        }
        app.send(b"M1!");
        if app.on_page {
            // The watch's page next to the face: the player alone, no way out (the watch keeps the keys).
            app.enter_controller(false);
        } else {
            app.go(Kind::Home);
        }

        let mut buf = [0u8; MSG_MAX];
        let mut volume_tick = None;
        loop {
            app.tick();
            let wait = app.wait();
            // Incoming audio packets can wake event() immediately. Let a
            // volume tick finish across those wakes without blocking audio.
            if let Some(ms) = app.pending_pulse.take() {
                if api.vibrate(if ms == 20 { 510 } else { 340 }, 31) == 0 {
                    volume_tick = Some(app.now().wrapping_add(ms));
                }
            }
            let event = api.event(volume_tick.map_or(wait, |end| {
                wait.min((end.wrapping_sub(app.now()) as i32).max(0) as u32)
            }));
            if volume_tick.is_some_and(|end| {
                after(app.now(), end) || event.as_ref().is_some_and(|e| e.kind != MESSAGE)
            }) {
                api.vibrate(0, 31);
                volume_tick = None;
            }
            match event {
                Some(e) if e.kind == BUTTON => {
                    // Back always walks the app's own screens; only a menu app may leave (a page never exits itself).
                    if app.back_pressed() && app.back() && !app.on_page {
                        app.leaving();
                        return 0;
                    }
                }
                Some(e) if e.kind == CROWN => app.crown(e.delta),
                Some(e) if e.kind == MESSAGE => {
                    while let Some(msg) = api.recv(&mut buf) {
                        app.phone(msg);
                    }
                }
                Some(e) if e.kind == PAUSE => {
                    // Going home from a page (even from the queue) only pauses it: exiting from a page crashed the
                    // watch, so a page app waits for its RESUME instead of returning.
                    app.seek_cancel();
                    app.leaving();
                    if !paused(api, app.on_page) {
                        return 0;
                    }
                    app.send(b"M1!");
                    app.hello_now();
                    app.refresh();
                }
                Some(e) if e.kind == LV => {
                    app.quit = false;
                    app.tap(e.x as u16, e.y, e.delta);
                    if app.quit && !app.on_page {
                        app.leaving();
                        return 0;
                    }
                }
                Some(e) if e.kind == TOUCH_DOWN => app.touch_down(e.x, e.y),
                Some(e) if e.kind == TOUCH_MOVE => app.touch_move(e.x, e.y),
                Some(e) if e.kind == TOUCH_UP => app.touch_up(e.x, e.y),
                _ => {}
            }
        }
    }
}
