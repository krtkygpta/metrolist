//! The watch as the phone's speaker: IMA ADPCM blocks on the app channel, played through the loader's audio record
//! (`docs/abi-1.4.md`, "Audio", in the pinned SDK).
//!
//! What the phone sends (`M1o`, `M1a`, `M1v`, `M1c`; `model.rs` has the frames):
//!
//! - `o rate up`: open the speaker for `rate` kHz. The phone sends 8 kHz with `up = 0`: 6.1 KiB/s of ADPCM fits a
//!   real BLE link with room to spare, and a 30 ms block fills the loader's 6 KiB queue with twice the time a 16 kHz
//!   one does.
//! - `a seq block`: one ADPCM block: 3 header bytes (predictor i16, index), then 4-bit codes, 122 of them at most.
//! - `v percent`, `c` stop.
//!
//! What the watch sends back: `F next room` - the block it plays next and how many more it can take - so the phone
//! sends only what fits. `R` says the speaker is open.
//!
//! # Why the ring
//!
//! Writing every block straight into the loader made the loader's queue the whole buffer, and a link that arrives
//! late or out of order is a hole in it. The app therefore holds [`RING`] blocks of its own: a block is stored by
//! `seq`, played only when it is the next one, and a block that is late gets [`GAP_MS`] to turn up before the ones
//! behind it go anyway. The phone is told about the ring's free slots plus what the loader already holds - the whole
//! pipeline's room - so the ring fills to its lip: about 3 s of sound stands between the phone and the speaker.
//!
//! # How much is held, and why
//!
//! The SDK's own player (`sdk/examples/ytmusic`) keeps 320 compressed blocks, 7 s, before it plays a note: it has the
//! file on the phone and encodes it many times faster than real time. This app has a live tap instead - the phone's
//! player as it plays - so it cannot get ahead by more than the sound it has already produced. What it can do is start
//! late: [`PREBUF`] blocks are in hand before the first write, and the ring is big enough that the phone is never
//! pushed back to a nearly empty buffer by a burst of slow link time.
//!
//! Nothing here may use the stack for samples: `audio_write` and `adpcm::decode_block` only take buffers inside the
//! app block, so every sample buffer is a `static mut`, and so is the PCM chunk handed to the loader.

use crate::model::Model;
use cmf_wp2_app::{adpcm, Api};

/// The rate the phone asks for: the watch plays 16 kHz and receives 2/3 of it when the link is slow.
pub const PLAY_KHZ: u8 = 16;
/// Codes in a block the phone sends: 119 code bytes, 3 header bytes and the 5-byte frame make its 128-byte limit.
/// 238 samples at 8 kHz, 29.75 ms - the block length has to be the phone's, or the two count the queue differently.
pub const BLOCK_CODES: usize = 119;
/// The widest block a host may send (the full IMA width), so the sample and ring buffers have room for one.
const MAX_CODES: usize = 122;
/// A block's samples: two per code, at the widest block.
const BLOCK_SAMPLES: usize = MAX_CODES * 2;
/// The most samples one block makes after the 2 -> 3 interpolation.
const OUT_SAMPLES: usize = BLOCK_SAMPLES * 3 / 2 + 4;
/// The loader's queue, in bytes (`docs/abi-1.4.md`, "Audio").
const QUEUE_BYTES: i32 = 6144;
/// How often the credit goes out while nothing is being written, so a stalled stream starts again.
pub const CREDIT_MS: u32 = 250;
/// The least time between two credits. A credit per block cost the link a frame back for every block forward, and the
/// app channel carried both directions over one connection: a block every 30 ms and an answer every 30 ms is twice the
/// frames the stream needs, and the frames it does not get are the blocks it plays late.
const CREDIT_GAP_MS: u32 = 90;
/// How often the app wakes while the speaker is open: the loader drains every 30 ms and the ring has to follow it.
pub const TICK_MS: u32 = 40;

/// Blocks the app holds. At the 8 kHz link one is 30 ms, so the ring is 2.9 s: the buffer has to carry a link stall,
/// because the phone's tap produces at 1x and cannot refill what a stall emptied.
const RING: usize = 96;
/// A block as it comes off the wire: 3 header bytes and at most 122 codes, with a byte to spare.
const MAX_BLOCK: usize = 3 + MAX_CODES + 1;
/// Blocks that have to be waiting before the speaker starts: 1.9 s. The stream starts one buffer deep, not at the
/// first eight blocks (240 ms, which a single slow frame ate): the price is a second of silence when the watch is
/// picked as the output, and the payoff is a stream that does not stutter.
const PREBUF: u32 = 64;
/// How long the ring waits for a block before the ones behind it play without it. It has to outlast a frame the stub
/// refused and the phone sent again behind later ones ([`crate::audio`], the phone's `REFUSALS`): too short and the
/// block is dropped although it is on its way.
const GAP_MS: u32 = 200;
/// A phone that stops filling the ring (the end of a song, a stall) still gets sound after this long, with whatever
/// arrived - a watch that waited for a full [`PREBUF`] from a phone that never fills it would stay silent for good.
const START_MS: u32 = 3000;

static mut RING_BUF: [[u8; MAX_BLOCK]; RING] = [[0; MAX_BLOCK]; RING];
static mut RING_LEN: [u8; RING] = [0; RING];
static mut SAMPLES: [i16; BLOCK_SAMPLES] = [0; BLOCK_SAMPLES];
static mut OUT: [i16; OUT_SAMPLES] = [0; OUT_SAMPLES];
static mut PCM: [u8; OUT_SAMPLES * 2] = [0; OUT_SAMPLES * 2];

/// One second-order section, Q14 coefficients, `y[n] = (b0 x[n] + b1 x[n-1] + b2 x[n-2] - a1 y[n-1] - a2 y[n-2])`.
/// The sum of five Q14 products overflows an i32, so it is accumulated in i64.
#[derive(Clone, Copy)]
struct Biquad {
    b0: i32,
    b1: i32,
    b2: i32,
    a1: i32,
    a2: i32,
    x1: i32,
    x2: i32,
    y1: i32,
    y2: i32,
}

impl Biquad {
    const fn new(b0: i32, b1: i32, b2: i32, a1: i32, a2: i32) -> Biquad {
        Biquad { b0, b1, b2, a1, a2, x1: 0, x2: 0, y1: 0, y2: 0 }
    }

    fn run(&mut self, x: i32) -> i32 {
        let acc = i64::from(self.b0) * i64::from(x)
            + i64::from(self.b1) * i64::from(self.x1)
            + i64::from(self.b2) * i64::from(self.x2)
            - i64::from(self.a1) * i64::from(self.y1)
            - i64::from(self.a2) * i64::from(self.y2);
        let y = (acc >> 14) as i32;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y.clamp(-32768, 32767)
    }
}

/// Fourth-order Butterworth at 4.8 kHz for 16 kHz audio: two sections, the two Qs of a 4th-order Butterworth
/// (0.5412 and 1.3066). Coefficients in Q14, from the RBJ cookbook at w0 = 2*pi*4800/16000.
const fn lowpass() -> [Biquad; 2] {
    [
        Biquad::new(5708, 11416, 5708, 5390, 1058),
        Biquad::new(7862, 15725, 7862, 7426, 7642),
    ]
}

/// The blocks held for reordering, by the phone's own `seq`. No `Api` in here, so the rules are host-tested.
struct Ring {
    /// The block that plays next.
    next: u16,
    /// The buffer slot `next` sits in. The blocks' bytes rotate with the head, so `RING_BUF[0]` is only the head
    /// while nothing has played yet.
    head: usize,
    /// Bit `i` set: slot `i` holds block `next + i`. A `u128` and not a `u32`: the ring is wider than 32 blocks.
    present: u128,
    /// One past the highest slot in use.
    high: u32,
}

impl Ring {
    const fn new() -> Ring {
        Ring { next: 0, head: 0, present: 0, high: 0 }
    }

    /// The buffer slot that holds logical slot `slot`: the data moves on with `next`, the bits do not.
    fn at(&self, slot: usize) -> usize {
        (self.head + slot) % RING
    }

    fn reset(&mut self) {
        *self = Ring::new();
    }

    /// Where block `seq` belongs, or `None` when it is already played, already here, or past the ring.
    fn slot(&self, seq: u16) -> Option<usize> {
        let d = seq.wrapping_sub(self.next) as i16;
        if d < 0 || d as usize >= RING {
            return None;
        }
        let slot = d as usize;
        if self.present & (1u128 << slot) != 0 {
            return None;
        }
        Some(slot)
    }

    fn put(&mut self, slot: usize) {
        self.present |= 1u128 << slot;
        self.high = self.high.max(slot as u32 + 1);
    }

    /// Blocks waiting in the ring.
    fn held(&self) -> u32 {
        self.present.count_ones()
    }

    /// Free slots: how many blocks the phone may send on from the head.
    fn room(&self) -> u32 {
        RING as u32 - self.held()
    }

    /// The next block is here.
    fn head(&self) -> bool {
        self.present & 1 != 0
    }

    fn empty(&self) -> bool {
        self.present == 0
    }

    /// Blocks from the head with no hole.
    fn contiguous(&self) -> u32 {
        (!self.present).trailing_zeros().min(RING as u32)
    }

    /// The head played: the next block is wanted.
    fn advance(&mut self) {
        if self.present & 1 == 0 {
            return;
        }
        self.shift();
    }

    /// The head is not coming: play the ones behind it.
    fn give_up(&mut self) {
        if self.present == 0 {
            return;
        }
        self.shift();
    }

    fn shift(&mut self) {
        self.present = (self.present >> 1) & ((1u128 << RING) - 1);
        self.next = self.next.wrapping_add(1);
        self.head = (self.head + 1) % RING;
        self.high = self.high.saturating_sub(1);
    }

    /// Blocks already played, for the log and the tests.
    fn played(&self) -> u16 {
        self.next
    }
}

/// The stream's state. The loader starts the speaker at the first write and drains its own queue; the ring in front
/// of it is what absorbs a link that runs late.
pub struct Stream {
    open: bool,
    /// When the credit last went out, for [`Stream::tick`].
    reported: u32,
    /// The stream comes at 2/3 of the play rate and is interpolated.
    up: bool,
    ring: Ring,
    /// The loader is being fed: the prebuffer is full, or the phone stopped filling it.
    started: bool,
    /// When the head block was first missed while later ones waited (0: the head is here).
    gap_from: u32,
    /// When the ring started filling, so a phone that never fills it still gets sound.
    filling_from: u32,
    /// 0..=100, squared before it is applied (the stock track level on a real watch is all or nothing).
    vol: u8,
    filter: [Biquad; 2],
    /// The last sample of the previous block, for the interpolation across the block boundary.
    hold: i16,
    /// `hold` is a real sample (the first block has nothing to carry).
    carried: bool,
    /// The loader closed the speaker under the stream (a call, an alarm, the panel going dark): nothing more plays
    /// until the app opens it again.
    lost: bool,
}

impl Stream {
    pub const fn new() -> Stream {
        Stream {
            open: false,
            reported: 0,
            up: false,
            ring: Ring::new(),
            started: false,
            gap_from: 0,
            filling_from: 0,
            vol: 100,
            filter: lowpass(),
            hold: 0,
            carried: false,
            lost: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The phone asked for the watch's speaker (`M1o rate up`).
    pub fn open(&mut self, api: &Api, rate_khz: u8, up: bool) {
        self.stop(api);
        self.open = api.audio_open(rate_khz) == 0;
        self.up = up;
        self.ring.reset();
        self.started = false;
        self.gap_from = 0;
        self.filling_from = api.now().max(1);
        self.reported = 0;
        self.hold = 0;
        self.carried = false;
        self.lost = false;
        self.filter = lowpass();
        let _ = api.audio_volume(100);
        if self.open {
            api.send(&Model::ready_frame());
            self.report(api);
        }
    }

    pub fn stop(&mut self, api: &Api) {
        if self.open {
            let _ = api.audio_close();
        }
        self.open = false;
        self.ring.reset();
        self.started = false;
    }

    pub fn set_volume(&mut self, percent: u8) {
        self.vol = percent.min(100);
    }

    pub fn volume(&self) -> u8 {
        self.vol
    }

    /// One ADPCM block (`M1a seq block`). It goes into the ring by its `seq`; what plays now is the block that
    /// follows the one just played, so a link that reorders frames no longer leaves a hole behind the late one.
    pub fn block(&mut self, api: &Api, seq: u16, block: &[u8]) {
        if !self.open || block.is_empty() {
            return;
        }
        if let Some(slot) = self.ring.slot(seq) {
            let at = self.ring.at(slot);
            let len = block.len().min(MAX_BLOCK);
            let buf = unsafe { &mut *core::ptr::addr_of_mut!(RING_BUF) };
            buf[at][..len].copy_from_slice(&block[..len]);
            let lens = unsafe { &mut *core::ptr::addr_of_mut!(RING_LEN) };
            lens[at] = len as u8;
            self.ring.put(slot);
        }
        self.drain(api);
        let now = api.now();
        if self.credit_due(now) {
            self.report(api);
        }
    }

    /// Moves the ring into the loader while it has room. Returns whether a block went out.
    fn drain(&mut self, api: &Api) -> bool {
        if !self.open {
            return false;
        }
        if !self.started {
            let ready = self.ring.contiguous() >= PREBUF;
            let waited = api.now().wrapping_sub(self.filling_from) >= START_MS;
            if !ready && !(waited && !self.ring.empty()) {
                return false;
            }
            self.started = true;
        }
        let mut wrote = false;
        // One question about the loader's queue for the whole pass, not one per block: the answer comes back over the
        // same app channel the stream's frames use, and the watch's app thread has nothing to spare.
        let mut queued = api.audio_queued().max(0);
        let block = self.block_bytes() as i32;
        loop {
            if self.ring.head() {
                if queued + block > QUEUE_BYTES {
                    break;
                }
                if !self.play_head(api) {
                    // The queue filled between the question and the write: the block keeps its place and the next
                    // tick plays it, instead of losing its 30 ms of the song for good.
                    break;
                }
                queued += block;
                self.gap_from = 0;
                wrote = true;
                continue;
            }
            if self.ring.empty() {
                break;
            }
            // A hole: hold the blocks behind it, but not for long - one lost block must cost 30 ms, not the
            // whole buffer behind it.
            let now = api.now();
            if self.gap_from == 0 {
                self.gap_from = now.max(1);
                break;
            }
            if now.wrapping_sub(self.gap_from) < GAP_MS {
                break;
            }
            self.ring.give_up();
        }
        wrote
    }

    /// Decodes the head block and hands it to the loader. The block leaves the ring only once the loader has taken
    /// some of its PCM, so a queue that filled behind the room check costs one tick instead of 30 ms of the song.
    /// Returns whether the block was played.
    fn play_head(&mut self, api: &Api) -> bool {
        let at = self.ring.at(0);
        let len = unsafe { *core::ptr::addr_of!(RING_LEN) }[at] as usize;
        let block = unsafe { &*core::ptr::addr_of!(RING_BUF) }[at];
        let decoded = decode_into(&block[..len.min(MAX_BLOCK)]);
        if decoded == 0 {
            // Not a block: nothing to play, and holding it would stall every block behind it.
            self.ring.advance();
            return false;
        }
        let n = if self.up { self.interpolate(decoded) } else { self.copy(decoded) };
        if !self.write(api, n) {
            return false;
        }
        self.ring.advance();
        if self.lost {
            // A closed speaker is not a full queue: writing on would keep decoding into nothing while the phone keeps
            // sending. Drop the stream instead, so the app sees it closed and opens it again (and says so to the phone).
            self.lost = false;
            self.open = false;
            self.ring.reset();
            self.started = false;
            self.gap_from = 0;
        }
        true
    }

    /// The 2 -> 3 interpolation: three samples for every two, at the input's times 0, 2/3 and 4/3. The sample at 4/3
    /// lands past the end of the block, so it is carried over to the next block's first call instead of guessing it.
    /// 244 input samples make 366 output samples, the same 732 bytes the credit counts.
    fn interpolate(&mut self, n: usize) -> usize {
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        let out = unsafe { &mut *core::ptr::addr_of_mut!(OUT) };
        let mut o = 0usize;
        if self.carried && n > 0 && o < OUT_SAMPLES {
            // The tail the previous block left: between its last sample and this block's first.
            let s = (2 * i32::from(self.hold) + i32::from(samples[0])) / 3;
            out[o] = self.shape(s) as i16;
            o += 1;
        }
        let mut i = 0usize;
        while i + 1 < n {
            let a = i32::from(samples[i]);
            let b = i32::from(samples[i + 1]);
            if o + 2 > OUT_SAMPLES {
                break;
            }
            out[o] = self.shape(a) as i16;
            out[o + 1] = self.shape((a + 2 * b) / 3) as i16;
            o += 2;
            if i + 2 >= n || o >= OUT_SAMPLES {
                // The last pair: its 4/3 sample needs this block's next sample, so the next block makes it.
                self.hold = samples[n - 1];
                self.carried = true;
                break;
            }
            out[o] = self.shape((2 * b + i32::from(samples[i + 2])) / 3) as i16;
            o += 1;
            i += 2;
        }
        o
    }

    /// The 8 kHz path: no rate change, and no filter either - the phone already limits the band to 3.4 kHz, so the
    /// only shaping left is the volume. A low-pass here would only take the top octave off the sound.
    fn copy(&mut self, n: usize) -> usize {
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        let out = unsafe { &mut *core::ptr::addr_of_mut!(OUT) };
        let n = n.min(OUT_SAMPLES);
        for i in 0..n {
            out[i] = self.level(i32::from(samples[i])) as i16;
        }
        n
    }

    /// The low-pass and the volume, one sample at a time: the 16 kHz path, where the interpolation's images have to go.
    fn shape(&mut self, s: i32) -> i32 {
        let y = self.filter[0].run(s);
        let y = self.filter[1].run(y);
        self.level(y)
    }

    /// The volume alone, one sample at a time.
    fn level(&mut self, s: i32) -> i32 {
        // Volume squared, Q15: 100 % is unity, 50 % is a quarter of it, and the crown's steps sound even.
        let v = i32::from(self.vol);
        let gain = v * v * 32768 / 10000;
        (s * gain) >> 15
    }

    /// Hands `n` samples (in `OUT`) to the loader, PCM in a static because the stack is not in the app block.
    /// Returns whether the loader took any of it: nothing taken is its queue full, and the caller may try again.
    fn write(&mut self, api: &Api, n: usize) -> bool {
        let out = unsafe { &*core::ptr::addr_of!(OUT) };
        let pcm = unsafe { &mut *core::ptr::addr_of_mut!(PCM) };
        let bytes = n * 2;
        for i in 0..n.min(OUT_SAMPLES) {
            let [lo, hi] = out[i].to_le_bytes();
            pcm[2 * i] = lo;
            pcm[2 * i + 1] = hi;
        }
        let mut sent = 0usize;
        while sent < bytes {
            let took = api.audio_write(&pcm[sent..bytes]);
            if took <= 0 {
                // 0: the loader's queue is full (it drains in 30 ms, the next write gets it); `-107`/`-12`: the
                // speaker is gone. Stop writing this block, and let the caller close the stream for the second case.
                if took < 0 {
                    self.lost = true;
                }
                break;
            }
            sent += took as usize;
        }
        sent > 0
    }

    /// Whether the phone may be told the ring's room now (`CREDIT_GAP_MS`), so the uplink is not a frame per block.
    fn credit_due(&self, now: u32) -> bool {
        now.wrapping_sub(self.reported) >= CREDIT_GAP_MS
    }

    /// `M1F next room`: the block the ring wants next and how many blocks the phone may still be ahead of it.
    ///
    /// The phone sends only `next + room`, so `room` is the whole pipeline's room, not the ring's free slots alone:
    /// a block the loader holds has left the ring but is still on the phone's side of the count, and a credit that
    /// forgot it would throttle the phone at half a ring. With the loader's share added the ring fills to its lip,
    /// and that - not half of it - is the buffer a stall has to eat.
    pub fn report(&mut self, api: &Api) {
        self.reported = api.now();
        let loader = (api.audio_queued().max(0) as usize / self.block_bytes()).min(RING);
        let room = (self.ring.room() as usize + loader).min(255) as u8;
        api.send(&Model::credit_frame(self.ring.played(), room));
    }

    /// One block's PCM bytes: 476 at 8 kHz, 714 with the 2 -> 3 interpolation. The phone's block, not the widest one:
    /// the loader's queue is 12 of these, and a block that does not fit is cut in half by `write`.
    fn block_bytes(&self) -> usize {
        let decoded = BLOCK_CODES * 2 * 2;
        if self.up { decoded * 3 / 2 } else { decoded }
    }

    /// Keeps the stream moving: the ring fills the loader as it drains, and a credit goes out even when no block
    /// arrived, so a stream that stopped has a way to start again.
    pub fn tick(&mut self, api: &Api, now: u32) {
        if !self.open {
            return;
        }
        let wrote = self.drain(api);
        if wrote && self.credit_due(now) {
            self.report(api);
        } else if now.wrapping_sub(self.reported) >= CREDIT_MS {
            self.report(api);
        }
    }
}

/// `adpcm::decode_block` into the samples static; returns the sample count (0 for a bad block).
fn decode_into(block: &[u8]) -> usize {
    let samples = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
    let scratch = unsafe { &mut *core::ptr::addr_of_mut!(PCM) };
    let n = adpcm::decode_block(block, scratch);
    if n == 0 || n / 2 > BLOCK_SAMPLES {
        return 0;
    }
    for (i, pair) in scratch[..n].chunks_exact(2).enumerate() {
        samples[i] = i16::from_le_bytes([pair[0], pair[1]]);
    }
    n / 2
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    fn rms(samples: &[i16]) -> f64 {
        let sum: f64 = samples.iter().skip(256).map(|s| f64::from(*s) * f64::from(*s)).sum();
        (sum / (samples.len() - 256) as f64).sqrt()
    }

    fn sine(hz: f64, n: usize) -> std::vec::Vec<i16> {
        (0..n)
            .map(|i| (10000.0 * (2.0 * std::f64::consts::PI * hz * i as f64 / 16_000.0).sin()) as i16)
            .collect()
    }

    fn filtered(hz: f64) -> std::vec::Vec<i16> {
        let mut f = lowpass();
        let mut out = std::vec::Vec::new();
        for s in sine(hz, 4_000) {
            let a = f[0].run(i32::from(s));
            let b = f[1].run(a);
            out.push(b as i16);
        }
        out
    }

    #[test]
    fn the_low_pass_keeps_music_and_cuts_the_image() {
        let pass = rms(&filtered(1_000.0));
        let stop = rms(&filtered(6_000.0));
        assert!(pass > 500.0, "1 kHz passes ({pass})");
        assert!(stop < pass / 3.0, "6 kHz is cut ({stop} against {pass})");
    }

    #[test]
    fn a_block_decodes_to_its_samples() {
        // An all-zero block: predictor 0, index 0, codes 0 (no step) - silent samples.
        let mut block = [0u8; 3 + 8];
        block[2] = 0;
        assert_eq!(decode_into(&block), 16);
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        assert!(samples[..16].iter().all(|s| *s == 0));
        // A header with an index past the table is not a block.
        assert_eq!(decode_into(&[0, 0, 89, 0]), 0);
        assert_eq!(decode_into(&[0, 0]), 0);
    }

    #[test]
    fn the_interpolation_makes_three_samples_of_two() {
        let mut s = Stream::new();
        s.up = true;
        // unity filter and volume, so the samples come out as interpolated
        s.filter = [Biquad::new(16384, 0, 0, 0, 0), Biquad::new(16384, 0, 0, 0, 0)];
        let samples = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
        for (i, v) in [0i16, 300, 600, 900].into_iter().enumerate() {
            samples[i] = v;
        }
        let n = s.interpolate(4);
        // 4 inputs: 0, 200, 400, 600, 800 - and the sample between 900 and the next block is carried.
        assert_eq!(n, 5);
        let out = unsafe { &*core::ptr::addr_of!(OUT) };
        assert_eq!(&out[..5], &[0, 200, 400, 600, 800]);
        assert!(s.carried);
        assert_eq!(s.hold, 900);

        // The next block starts with the carried tail: (2 * 900 + 1200) / 3 = 1000, then its own interpolation.
        let samples = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
        for (i, v) in [1200i16, 1500, 1800, 2100].into_iter().enumerate() {
            samples[i] = v;
        }
        let n = s.interpolate(4);
        let out = unsafe { &*core::ptr::addr_of!(OUT) };
        assert_eq!(n, 6);
        assert_eq!(out[0], 1000);
        assert_eq!(out[1], 1200);
        assert_eq!(out[2], 1400);
    }

    #[test]
    fn the_volume_is_squared() {
        let mut s = Stream::new();
        s.filter = [Biquad::new(16384, 0, 0, 0, 0), Biquad::new(16384, 0, 0, 0, 0)];
        s.set_volume(100);
        assert_eq!(s.shape(1000), 1000);
        s.set_volume(50);
        assert_eq!(s.shape(1000), 250);
        s.set_volume(0);
        assert_eq!(s.shape(1000), 0);
    }

    #[test]
    fn the_ring_plays_in_order_and_gives_up_on_a_late_block() {
        let mut r = Ring::new();
        assert_eq!(r.slot(0), Some(0));
        r.put(0);
        assert_eq!(r.slot(1), Some(1));
        r.put(1);
        assert_eq!(r.slot(1), None, "a resent block is not stored twice");
        assert_eq!(r.contiguous(), 2);
        assert!(r.head());
        r.advance();
        assert_eq!(r.played(), 1);
        assert_eq!(r.held(), 1);
        assert_eq!(r.room(), RING as u32 - 1);

        // Block 2 is late: 3 is here but may not play ahead of it.
        assert_eq!(r.slot(3), Some(2));
        r.put(2);
        r.advance();
        assert!(!r.head(), "block 2 never arrived");
        assert!(!r.empty());
        r.give_up();
        assert_eq!(r.played(), 3, "the missing block 2 is given up on");
        assert!(r.head(), "block 3 is next now");
        assert_eq!(r.slot(1), None, "an old block cannot come back");

        // Past the ring's end, or behind it, is not a home.
        assert_eq!(r.slot(r.next.wrapping_add(RING as u16)), None);
        assert_eq!(r.slot(r.next.wrapping_sub(1)), None);
    }

    #[test]
    fn the_ring_buffer_rotates_with_the_block_that_plays_next() {
        let mut r = Ring::new();
        for i in 0..3u16 {
            let slot = r.slot(i).unwrap();
            assert_eq!(r.at(slot), i as usize);
            r.put(slot);
        }
        r.advance();
        // Block 1 is next and its bytes are in physical slot 1: reading slot 0 would play block 0 again, forever.
        assert_eq!(r.at(0), 1);
        r.advance();
        assert_eq!(r.at(0), 2);
        // The head wraps round the buffer instead of walking off its end.
        for _ in 0..(RING - 2) {
            r.shift();
        }
        assert_eq!(r.at(0), 0);
    }

    #[test]
    fn the_ring_room_is_what_the_phone_is_told() {
        let mut r = Ring::new();
        assert_eq!(r.room(), RING as u32);
        for i in 0..RING {
            assert_eq!(r.slot(i as u16), Some(i));
            r.put(i);
        }
        assert_eq!(r.room(), 0, "full: the phone sends nothing more");
        assert_eq!(r.contiguous(), RING as u32);
    }

    #[test]
    fn a_phone_block_is_476_bytes_at_8_khz_and_714_upsampled() {
        let mut s = Stream::new();
        assert_eq!(s.block_bytes(), 476);
        // 6144 / 476: twelve blocks, 357 ms of the loader's queue.
        assert_eq!(QUEUE_BYTES / s.block_bytes() as i32, 12);
        s.up = true;
        assert_eq!(s.block_bytes(), 714);
        // 6144 / 714: eight blocks, 183 ms - what the 2 -> 3 stream got out of the same queue.
        assert_eq!(QUEUE_BYTES / s.block_bytes() as i32, 8);
    }

    #[test]
    fn a_stream_that_was_never_opened_is_closed() {
        let s = Stream::new();
        assert!(!s.is_open());
        assert_eq!(s.ring.played(), 0);
        assert_eq!(s.vol, 100);
        assert!(!s.started);
    }
}
