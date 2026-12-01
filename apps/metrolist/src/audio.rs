//! The watch as the phone's speaker: IMA ADPCM blocks on the app channel, played through the loader's audio record
//! (`docs/abi-1.4.md`, "Audio", in the pinned SDK).
//!
//! What the phone sends (`M1o`, `M1a`, `M1v`, `M1c`; `model.rs` has the frames):
//!
//! - `o rate up`: open the speaker for `rate` kHz. With `up` the blocks come at 2/3 of that rate (a phone link
//!   carries about 0.8x of 16 kHz ADPCM, so the host sends 10.67 kHz and the watch interpolates 2 -> 3) and a
//!   fourth-order low-pass at 4.8 kHz takes the image out, as `docs/speaker-tuning.md` describes.
//! - `a seq block`: one ADPCM block: 3 header bytes (predictor i16, index), then 4-bit codes, 122 of them at most.
//! - `v percent`, `c` stop.
//!
//! What the watch sends back: `F next room` after every block, so the phone sends only what still fits the loader's
//! 6 KiB queue - the stream then follows the watch's own DAC clock instead of the link's speed. `R` says the
//! speaker is open.
//!
//! Nothing here may use the stack for samples: `audio_write` and `adpcm::decode_block` only take buffers inside the
//! app block, so every sample buffer is a `static mut`, and so is the PCM chunk handed to the loader.

use crate::model::Model;
use cmf_wp2_app::{adpcm, Api};

/// The rate the phone asks for: the watch plays 16 kHz and receives 2/3 of it when the link is slow.
pub const PLAY_KHZ: u8 = 16;
/// Codes in a full block, as `wp2apps play` sends them (122 code bytes + 3 header + 3 frame = 128 B).
pub const BLOCK_CODES: usize = 122;
/// A block's samples: two per code.
const BLOCK_SAMPLES: usize = BLOCK_CODES * 2;
/// The most samples one block makes after the 2 -> 3 interpolation.
const OUT_SAMPLES: usize = BLOCK_SAMPLES * 3 / 2 + 4;
/// The loader's queue, in bytes (`docs/abi-1.4.md`, "Audio").
const QUEUE_BYTES: i32 = 6144;
/// How often the credit goes out while nothing is being written, so a stalled stream starts again.
pub const CREDIT_MS: u32 = 250;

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

/// The stream's state. The loader starts the speaker at the first write and drains its own queue; the credit flow
/// keeps it fed.
pub struct Stream {
    open: bool,
    /// When the credit last went out, for [`Stream::tick`].
    reported: u32,
    /// The stream comes at 2/3 of the play rate and is interpolated.
    up: bool,
    /// The next block the watch wants.
    next: u16,
    /// 0..=100, squared before it is applied (the stock track level on a real watch is all or nothing).
    vol: u8,
    filter: [Biquad; 2],
    /// The last sample of the previous block, for the interpolation across the block boundary.
    hold: i16,
    /// `hold` is a real sample (the first block has nothing to carry).
    carried: bool,
}

impl Stream {
    pub const fn new() -> Stream {
        Stream { open: false, reported: 0, up: false, next: 0, vol: 100, filter: lowpass(), hold: 0, carried: false }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The phone asked for the watch's speaker (`M1o rate up`).
    pub fn open(&mut self, api: &Api, rate_khz: u8, up: bool) {
        self.stop(api);
        self.open = api.audio_open(rate_khz) == 0;
        self.up = up;
        self.next = 0;
        self.reported = 0;
        self.hold = 0;
        self.carried = false;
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
    }

    pub fn set_volume(&mut self, percent: u8) {
        self.vol = percent.min(100);
    }

    pub fn volume(&self) -> u8 {
        self.vol
    }

    /// One ADPCM block (`M1a seq block`). A block the phone resent is played once; a block that is ahead is taken
    /// as is, so one lost block costs one click and not the stream.
    pub fn block(&mut self, api: &Api, seq: u16, block: &[u8]) {
        if !self.open {
            return;
        }
        let ahead = seq.wrapping_sub(self.next);
        if ahead != 0 && ahead > 0x8000 {
            // Older than what the watch wants: a block already played.
            return;
        }
        self.next = seq.wrapping_add(1);
        let decoded = decode_into(block);
        if decoded == 0 {
            self.report(api);
            return;
        }
        let n = if self.up { self.interpolate(decoded) } else { self.copy(decoded) };
        self.write(api, n);
        self.report(api);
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

    /// The 16 kHz path: filter in place, no rate change.
    fn copy(&mut self, n: usize) -> usize {
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        let out = unsafe { &mut *core::ptr::addr_of_mut!(OUT) };
        let n = n.min(OUT_SAMPLES);
        for i in 0..n {
            out[i] = self.shape(i32::from(samples[i])) as i16;
        }
        n
    }

    /// The low-pass and the volume, one sample at a time.
    fn shape(&mut self, s: i32) -> i32 {
        let y = self.filter[0].run(s);
        let y = self.filter[1].run(y);
        // Volume squared, Q15: 100 % is unity, 50 % is a quarter of it, and the crown's steps sound even.
        let v = i32::from(self.vol);
        let gain = v * v * 32768 / 10000;
        (y * gain) >> 15
    }

    /// Hands `n` samples (in `OUT`) to the loader, PCM in a static because the stack is not in the app block.
    fn write(&mut self, api: &Api, n: usize) {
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
                // 0: the loader's queue is full; `-107`/`-12`: not open any more. Stop writing this block.
                break;
            }
            sent += took as usize;
        }
    }

    /// `M1F next room`: the next block wanted and how many full blocks still fit the loader's queue.
    pub fn report(&mut self, api: &Api) {
        self.reported = api.now();
        let queued = api.audio_queued().max(0);
        let per_block = self.block_bytes() as i32;
        let room = ((QUEUE_BYTES - queued).max(0) / per_block.max(1)).clamp(0, 255) as u8;
        api.send(&Model::credit_frame(self.next, room));
    }

    /// One block's PCM bytes after interpolation: 732 for a full block with `up`.
    fn block_bytes(&self) -> usize {
        let decoded = BLOCK_SAMPLES * 2;
        if self.up { decoded * 3 / 2 } else { decoded }
    }

    /// Keeps a stalled stream moving: with nothing written, the phone is waiting for a credit that would never come.
    pub fn tick(&mut self, api: &Api, now: u32) {
        if !self.open {
            return;
        }
        if now.wrapping_sub(self.reported) >= CREDIT_MS {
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
    fn a_full_block_is_732_bytes_upsampled() {
        let mut s = Stream::new();
        assert_eq!(s.block_bytes(), 488);
        s.up = true;
        assert_eq!(s.block_bytes(), 732);
        // 6144 / 732: the room the phone is told about.
        assert_eq!(QUEUE_BYTES / s.block_bytes() as i32, 8);
    }

    #[test]
    fn a_stream_that_was_never_opened_is_closed() {
        let s = Stream::new();
        assert!(!s.is_open());
        assert_eq!(s.next, 0);
        assert_eq!(s.vol, 100);
    }
}
