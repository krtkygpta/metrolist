//! The watch as the phone's speaker: IMA ADPCM blocks on the app channel, played through the loader's audio record
//! (`docs/abi-1.4.md`, "Audio", in the pinned SDK).
//!
//! Blocks keep their wire sequence. Duplicates are ignored, short gaps retain their sample duration with a
//! bounded fade to silence, and a larger discontinuity starts a fresh prime. Each refill timeout starts with the
//! first newly buffered block. PCM stays pending until the loader accepts every byte.
//!
//! Sample buffers stay in the app image because the loader's audio API cannot consume stack pointers.

use crate::model::Model;
use cmf_wp2_app::{Api, adpcm};

/// The rate the phone asks for: the watch plays 16 kHz and receives 2/3 of it when the link is slow.
pub const PLAY_KHZ: u8 = 16;
/// Codes in a block the phone sends: 119 code bytes, 3 header bytes and the 5-byte frame make its 128-byte limit.
/// 238 samples at 8 kHz, 29.75 ms - the block length has to be the phone's, or the two count the ring differently.
pub const BLOCK_CODES: usize = 119;
/// The widest block a host may send (the full IMA width), so the sample and ring buffers have room for one.
const MAX_CODES: usize = 122;
/// A block's samples: two per code, at the widest block.
const BLOCK_SAMPLES: usize = MAX_CODES * 2;
/// The most samples one block makes after the 2 -> 3 interpolation.
const OUT_SAMPLES: usize = BLOCK_SAMPLES * 3 / 2 + 4;

/// How often the app wakes while blocks wait for the speaker: the loader drains a block every 30 ms, and a block that
/// is handed over late is a gap in the sound.
pub const PUMP_MS: u32 = 8;

/// Keep room for a burst after a delayed phone acknowledgement.
const RING: usize = 64;
const EXT_BYTES: usize = RING * MAX_BLOCK;
/// Start promptly on switch/seek. Build a larger cushion only after starvation.
const PREBUF: usize = 18;
const PREBUF_AGAIN: usize = 32;
const START_MS: u32 = 1100;

/// A block as it comes off the wire: 3 header bytes and at most 122 codes.
const MAX_BLOCK: usize = 3 + MAX_CODES;
const MAX_GAP: usize = 4;
const CONCEALED: u8 = 0x80;

static mut RING_BUF: [[u8; MAX_BLOCK]; RING] = [[0; MAX_BLOCK]; RING];
static mut RING_LEN: [u8; RING * 2] = [0; RING * 2];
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
        Biquad {
            b0,
            b1,
            b2,
            a1,
            a2,
            x1: 0,
            x2: 0,
            y1: 0,
            y2: 0,
        }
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
        y.clamp(-131072, 131071)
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

/// The stream's state. The loader starts the speaker at the first write and drains its own queue; the ring in front
/// of it is what absorbs a link that runs late.
pub struct Stream {
    extra: Option<cmf_wp2_app::memory::Arena<'static>>,
    open: bool,
    /// The stream comes at 2/3 of the play rate and is interpolated.
    up: bool,
    /// The oldest block in the ring, and how many are in it.
    head: usize,
    count: usize,
    next_seq: Option<u16>,
    rate_khz: u8,
    last_sample: i16,
    recovering: bool,
    /// Enough blocks came to start the sound.
    primed: bool,
    /// The sound started once already: after a dry spell it waits for [`PREBUF_AGAIN`] instead of [`PREBUF`].
    started: bool,
    /// When the ring started filling, so a phone that never fills it still gets sound.
    filling_from: u32,
    /// 0..=100, squared before it is applied (the stock track level on a real watch is all or nothing).
    vol: u8,
    gain: i32,
    pub eq: u8,
    tone: [Biquad; 5],
    pub custom: [u8; 5],
    filter: [Biquad; 2],
    /// The last sample of the previous block, for the interpolation across the block boundary.
    hold: i16,
    /// `hold` is a real sample (the first block has nothing to carry).
    carried: bool,
    /// The block being played: its PCM in `PCM`, and how many bytes of it the loader took.
    pcm_len: usize,
    pcm_off: usize,
}

impl Stream {
    // Only compressed packets use the optional arena. Audio writes and
    // LVGL images still use memory in the app image.
    pub fn reserve(&mut self, api: &'static Api) {
        if !self.open || self.extra.is_some() { return; }
        self.extra = cmf_wp2_app::memory::Memory::open(api)
            .and_then(|mem| mem.take(EXT_BYTES..=EXT_BYTES))
            .ok();
    }
    fn capacity(&self) -> usize {
        if self.extra.is_some() { RING * 2 } else { RING }
    }
    fn packet(&mut self, index: usize) -> &mut [u8] {
        if index < RING {
            // This app has one stream and the event loop owns its packet buffer.
            return unsafe { &mut (*core::ptr::addr_of_mut!(RING_BUF))[index] };
        }
        let offset = (index - RING) * MAX_BLOCK;
        &mut self.extra.as_mut().unwrap().as_mut_slice()[offset..offset + MAX_BLOCK]
    }
    pub const fn new() -> Stream {
        Stream {
            extra: None,
            open: false,
            up: false,
            head: 0,
            count: 0,
            next_seq: None,
            rate_khz: 8,
            last_sample: 0,
            recovering: false,
            primed: false,
            started: false,
            filling_from: 0,
            vol: 100,
            gain: 0,
            eq: 0,
            tone: [Biquad::new(16384, 0, 0, 0, 0); 5],
            custom: [9; 5],
            filter: lowpass(),
            hold: 0,
            carried: false,
            pcm_len: 0,
            pcm_off: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Blocks are waiting for the speaker: the loop has to wake for them.
    pub fn waiting(&self) -> bool {
        self.open && (self.count > 0 || self.pcm_off < self.pcm_len)
    }

    /// The phone asked for the watch's speaker (`M1o rate up`).
    pub fn open(&mut self, api: &Api, rate_khz: u8, up: bool) {
        // Seeks and sequence gaps reset the decoder. A same-rate restart must
        // not race the asynchronous shutdown of the loader's audio track.
        if !self.open || rate_khz != self.rate_khz {
            self.stop(api);
            self.open = api.audio_open(rate_khz) == 0;
            if self.open {
                let _ = api.audio_volume(100);
            }
        }
        self.next_seq = None;
        self.last_sample = 0;
        self.recovering = false;
        self.up = up;
        self.rate_khz = rate_khz;
        self.head = 0;
        self.count = 0;
        self.primed = false;
        self.started = false;
        self.filling_from = api.now().max(1);
        self.hold = 0;
        self.carried = false;
        self.pcm_len = 0;
        self.pcm_off = 0;
        self.gain = 0;
        self.set_eq(self.eq);
        self.filter = lowpass();
        if !up && rate_khz == 8 {
            // Q14 Butterworth at 3.2 kHz: attenuate noise added by ADPCM after phone EQ.
            self.filter[0] = Biquad::new(10468, 20937, 10468, 18727, 6763);
        }
        if self.open {
            api.send(&Model::ready_frame());
        }
    }

    pub fn stop(&mut self, api: &Api) {
        if self.open {
            let _ = api.audio_close();
        }
        self.open = false;
        self.extra = None;
        self.next_seq = None;
        self.last_sample = 0;
        self.recovering = false;
        self.head = 0;
        self.count = 0;
        self.primed = false;
        self.started = false;
        self.pcm_len = 0;
        self.pcm_off = 0;
    }

    // RBJ peak filters at 170/380/1150/1900/2700 Hz, Q 1.3/.75/1.2/1.65/.78.
    // Precomputed Q14 (b0,b1,b2,a2), a1=b1, -9 to +9 dB at 8 kHz.
    pub fn set_eq(&mut self, eq: u8) {
        const COEFF: [[[i16; 4]; 19]; 5] = [
            [
                [15547, -29906, 14627, 13790],
                [15644, -30039, 14665, 13925],
                [15739, -30165, 14697, 14052],
                [15833, -30286, 14725, 14174],
                [15926, -30401, 14748, 14290],
                [16018, -30510, 14766, 14400],
                [16110, -30613, 14779, 14504],
                [16201, -30712, 14787, 14604],
                [16292, -30806, 14790, 14698],
                [16384, -30895, 14788, 14788],
                [16476, -30979, 14781, 14873],
                [16569, -31059, 14769, 14954],
                [16663, -31135, 14752, 15031],
                [16759, -31207, 14729, 15103],
                [16855, -31276, 14701, 15172],
                [16954, -31340, 14667, 15238],
                [17056, -31402, 14628, 15300],
                [17159, -31460, 14583, 15359],
                [17266, -31515, 14532, 15414],
            ],
            [
                [13767, -23565, 10888, 8270],
                [14046, -23896, 10954, 8617],
                [14328, -24217, 11009, 8953],
                [14612, -24528, 11050, 9278],
                [14898, -24829, 11079, 9593],
                [15187, -25120, 11095, 9898],
                [15480, -25401, 11096, 10192],
                [15776, -25673, 11084, 10476],
                [16078, -25934, 11056, 10750],
                [16384, -26186, 11013, 11013],
                [16696, -26429, 10955, 11267],
                [17015, -26661, 10880, 11511],
                [17341, -26885, 10788, 11745],
                [17675, -27100, 10678, 11969],
                [18018, -27306, 10550, 12184],
                [18371, -27503, 10404, 12391],
                [18735, -27691, 10237, 12588],
                [19111, -27872, 10051, 12777],
                [19499, -28045, 9843, 12958],
            ],
            [
                [12636, -13094, 8514, 4766],
                [13016, -13359, 8561, 5194],
                [13404, -13619, 8594, 5614],
                [13801, -13874, 8609, 6026],
                [14206, -14124, 8608, 6429],
                [14620, -14368, 8588, 6824],
                [15044, -14606, 8549, 7209],
                [15479, -14839, 8489, 7584],
                [15925, -15065, 8408, 7950],
                [16384, -15285, 8305, 8305],
                [16856, -15499, 8179, 8651],
                [17342, -15706, 8028, 8985],
                [17843, -15907, 7851, 9310],
                [18361, -16101, 7647, 9624],
                [18896, -16289, 7415, 9928],
                [19451, -16471, 7154, 10221],
                [20026, -16646, 6862, 10504],
                [20623, -16815, 6538, 10776],
                [21244, -16977, 6179, 11039],
            ],
            [
                [12827, -1706, 8915, 5358],
                [13191, -1739, 8967, 5775],
                [13562, -1771, 9005, 6183],
                [13940, -1802, 9028, 6583],
                [14325, -1833, 9033, 6974],
                [14718, -1863, 9021, 7355],
                [15120, -1892, 8991, 7727],
                [15531, -1920, 8942, 8089],
                [15952, -1948, 8872, 8440],
                [16384, -1974, 8782, 8782],
                [16828, -2000, 8669, 9112],
                [17284, -2026, 8533, 9433],
                [17754, -2050, 8373, 9743],
                [18239, -2073, 8188, 10043],
                [18739, -2096, 7977, 10332],
                [19257, -2118, 7738, 10611],
                [19793, -2139, 7470, 10879],
                [20350, -2159, 7172, 11138],
                [20927, -2179, 6843, 11387],
            ],
            [
                [11326, 8929, 5762, 704],
                [11807, 9174, 5752, 1174],
                [12306, 9419, 5721, 1642],
                [12823, 9662, 5668, 2108],
                [13361, 9903, 5593, 2570],
                [13919, 10142, 5492, 3027],
                [14500, 10379, 5365, 3480],
                [15103, 10613, 5209, 3928],
                [15731, 10843, 5022, 4369],
                [16384, 11070, 4804, 4804],
                [17064, 11294, 4550, 5231],
                [17774, 11513, 4261, 5650],
                [18513, 11728, 3933, 6062],
                [19285, 11938, 3563, 6464],
                [20091, 12144, 3151, 6858],
                [20933, 12345, 2693, 7242],
                [21814, 12540, 2187, 7617],
                [22736, 12731, 1629, 7981],
                [23701, 12916, 1019, 8336],
            ],
        ];
        self.eq = eq.min(7);
        let gains = self.settings();
        for (i, section) in self.tone.iter_mut().enumerate() {
            let [b0, b1, b2, a2] = COEFF[i][gains[i] as usize].map(i32::from);
            *section = Biquad::new(b0, b1, b2, b1, a2);
        }
    }

    pub fn settings(&self) -> [u8; 5] {
        match self.eq {
            1 => [9, 9, 6, 7, 0],
            2 => [12, 13, 8, 8, 3],
            3 => [14, 16, 9, 8, 6],
            4 => self.custom,
            5 => [6, 5, 14, 10, 7],   // Voice
            6 => [9, 8, 10, 11, 13],  // Bright
            7 => [12, 13, 6, 10, 12], // Punch
            _ => [9; 5],
        }
    }

    fn equalize(&mut self, mut x: i32) -> i32 {
        if self.eq != 0 {
            for filter in &mut self.tone {
                x = filter.run(x);
            }
        }
        x
    }

    pub fn set_volume(&mut self, percent: u8) {
        self.vol = percent.min(100);
    }

    pub fn volume(&self) -> u8 {
        self.vol
    }

    pub fn block(&mut self, api: &Api, seq: u16, block: &[u8]) {
        if !self.open || !(4..=MAX_BLOCK).contains(&block.len()) || block[2] > 88 {
            return;
        }
        let gap = if let Some(next) = self.next_seq {
            let delta = seq.wrapping_sub(next) as i16;
            if delta < 0 {
                return;
            }
            delta as usize
        } else {
            0
        };
        let gap = if gap > MAX_GAP {
            self.open(api, self.rate_khz, self.up);
            if !self.open {
                return;
            }
            0
        } else {
            gap
        };
        if self.count + gap + 1 > self.capacity() {
            return;
        }
        if self.count == 0 && !self.primed {
            self.filling_from = api.now();
        }

        let lens = unsafe { &mut *core::ptr::addr_of_mut!(RING_LEN) };
        for _ in 0..gap {
            let slot = (self.head + self.count) % self.capacity();
            lens[slot] = CONCEALED | (block.len() - 3) as u8;
            self.count += 1;
        }
        let slot = (self.head + self.count) % self.capacity();
        self.packet(slot)[..block.len()].copy_from_slice(block);
        lens[slot] = block.len() as u8;
        self.count += 1;
        self.next_seq = Some(seq.wrapping_add(1));
        self.pump(api);
    }

    /// Gives the speaker the sound while its queue has room: the next block is decoded when the one before it is all
    /// taken. A ring that ran dry waits for a fresh prime before it goes on.
    pub fn pump(&mut self, api: &Api) {
        if !self.open {
            return;
        }
        if !self.primed {
            let need = if self.started { PREBUF_AGAIN } else { PREBUF };
            let waited = api.now().wrapping_sub(self.filling_from) >= START_MS;
            if self.count < need && !(waited && self.count > 0) {
                return;
            }
            self.primed = true;
            self.started = true;
        }
        loop {
            if self.pcm_off >= self.pcm_len {
                if self.count == 0 {
                    // The ring ran dry: the next sound waits for a fresh prime, so a slow moment is not heard.
                    self.primed = false;
                    return;
                }
                let at = self.head;
                let len = unsafe { *core::ptr::addr_of!(RING_LEN) }[at] as usize;

                self.head = (self.head + 1) % self.capacity();
                self.count -= 1;
                let concealed = len & usize::from(CONCEALED) != 0;
                let decoded = if concealed {
                    let n = (len & 0x7f) * 2;
                    let samples = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
                    for (i, sample) in samples[..n].iter_mut().enumerate() {
                        *sample =
                            (i32::from(self.last_sample) * (n - 1 - i) as i32 / n as i32) as i16;
                    }
                    self.recovering = true;
                    n
                } else {
                    decode_into(&self.packet(at)[..len.min(MAX_BLOCK)])
                };
                self.pcm_off = 0;
                self.pcm_len = 0;
                if decoded == 0 {
                    // Not a block: nothing to play, and holding it would stall every block behind it.
                    continue;
                }
                let samples = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
                if !concealed && self.recovering {
                    let fade = decoded.min(32);
                    for (i, sample) in samples[..fade].iter_mut().enumerate() {
                        *sample = (i32::from(*sample) * (i + 1) as i32 / fade as i32) as i16;
                    }
                    self.recovering = false;
                }
                self.last_sample = samples[decoded - 1];
                let n = if self.up {
                    self.interpolate(decoded)
                } else {
                    self.copy(decoded)
                };
                self.pcm_len = self.pack(n);
                if self.pcm_len == 0 {
                    continue;
                }
            }
            let pcm = unsafe { &*core::ptr::addr_of!(PCM) };
            let took = api.audio_write(&pcm[self.pcm_off..self.pcm_len]);
            if took < 0 {
                // The speaker is gone (a call, an alarm, the panel going dark): close the stream, so the app sees it
                // closed and opens it again.
                self.stop(api);
                return;
            }
            let took = (took as usize) & !1;
            if took == 0 {
                // The loader's queue is full: it drains in 30 ms, and the block keeps its place until then.
                return;
            }
            self.pcm_off = (self.pcm_off + took).min(self.pcm_len);
        }
    }

    /// The 2 -> 3 interpolation: three samples for every two, at the input's times 0, 2/3 and 4/3. The sample at 4/3
    /// lands past the end of the block, so it is carried over to the next block's first call instead of guessing it.
    /// 244 input samples make 366 output samples, the same 732 bytes the loader counts.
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

    /// Apply the post-decoder filter and ramp each gain change over at most 4 ms.
    fn copy(&mut self, n: usize) -> usize {
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        let out = unsafe { &mut *core::ptr::addr_of_mut!(OUT) };
        let n = n.min(OUT_SAMPLES);
        let target = self.level(32768);
        let start = self.gain;
        for i in 0..n {
            let x = i32::from(samples[i]);
            let y = if self.rate_khz == 8 {
                let filtered = self.filter[0].run(x);
                self.equalize(filtered)
            } else {
                x
            };
            if self.gain != target {
                self.gain = start + (target - start) * (i + 1) as i32 / 32;
            }
            let mut v = ((i64::from(y) * i64::from(self.gain)) >> 15) as i32;
            // A soft knee above normal listening levels, after the single gain stage.
            // Limit even Flat. Saturating gently avoids wrap on bright transients.
            let knee = match self.eq {
                1 => 6400,
                0 => 10000,
                _ => 8200,
            };
            if v.abs() > knee {
                let over = v.abs() - knee;
                v = v.signum() * (knee + (over * 3300) / (3300 + over));
            }
            out[i] = v as i16;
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

    /// Packs `n` samples of `OUT` into `PCM` (16-bit little endian) and returns the byte count.
    fn pack(&mut self, n: usize) -> usize {
        let out = unsafe { &*core::ptr::addr_of!(OUT) };
        let pcm = unsafe { &mut *core::ptr::addr_of_mut!(PCM) };
        let n = n.min(OUT_SAMPLES);
        for i in 0..n {
            let [lo, hi] = out[i].to_le_bytes();
            pcm[2 * i] = lo;
            pcm[2 * i + 1] = hi;
        }
        n * 2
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
    static BUFFERS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn rms(samples: &[i16]) -> f64 {
        let sum: f64 = samples
            .iter()
            .skip(256)
            .map(|s| f64::from(*s) * f64::from(*s))
            .sum();
        (sum / (samples.len() - 256) as f64).sqrt()
    }

    fn sine(hz: f64, n: usize) -> std::vec::Vec<i16> {
        (0..n)
            .map(|i| {
                (10000.0 * (2.0 * std::f64::consts::PI * hz * i as f64 / 16_000.0).sin()) as i16
            })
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
        let _buffers = BUFFERS.lock().unwrap();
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
        let _buffers = BUFFERS.lock().unwrap();
        let mut s = Stream::new();
        s.up = true;
        // unity filter and volume, so the samples come out as interpolated
        s.filter = [
            Biquad::new(16384, 0, 0, 0, 0),
            Biquad::new(16384, 0, 0, 0, 0),
        ];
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
        s.filter = [
            Biquad::new(16384, 0, 0, 0, 0),
            Biquad::new(16384, 0, 0, 0, 0),
        ];
        s.set_volume(100);
        assert_eq!(s.shape(1000), 1000);
        s.set_volume(50);
        assert_eq!(s.shape(1000), 250);
        s.set_volume(0);
        assert_eq!(s.shape(1000), 0);
    }

    #[test]
    fn prime_covers_a_stall_but_bounds_seek_latency() {
        // 238 samples a block at 8 kHz: 29.75 ms.
        let samples = PREBUF * BLOCK_CODES * 2;
        assert!(
            (4_200..=4_400).contains(&samples),
            "the prime is {samples} samples at 8 kHz"
        );
        assert!(RING > PREBUF, "the ring holds the prime and more");
        assert!(
            PREBUF_AGAIN > PREBUF,
            "a dry ring gets more jitter protection"
        );
    }

    #[test]
    fn a_block_is_476_bytes_at_8_khz_and_714_upsampled() {
        let _buffers = BUFFERS.lock().unwrap();
        let mut s = Stream::new();
        let samples = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
        for i in 0..BLOCK_CODES * 2 {
            samples[i] = 100;
        }
        let n = s.copy(BLOCK_CODES * 2);
        assert_eq!(s.pack(n), 476);
        s.up = true;
        s.filter = [
            Biquad::new(16384, 0, 0, 0, 0),
            Biquad::new(16384, 0, 0, 0, 0),
        ];
        // A block after the first one starts with the tail the block before it carried over.
        s.carried = true;
        s.hold = 100;
        let n = s.interpolate(BLOCK_CODES * 2);
        assert_eq!(s.pack(n), 714);
    }

    #[test]
    fn a_stream_that_was_never_opened_is_closed() {
        let s = Stream::new();
        assert!(!s.is_open());
        assert!(!s.waiting());
        assert_eq!(s.count, 0);
        assert_eq!(s.vol, 100);
        assert!(!s.primed);
    }
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    static NOW: AtomicU32 = AtomicU32::new(1);
    static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
    static BYTES: AtomicUsize = AtomicUsize::new(0);
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn rect(_: i16, _: i16, _: u16, _: u16, _: u16) {}
    extern "C" fn text(_: i16, _: i16, _: *const u8, _: usize, _: u16) {}
    extern "C" fn present() {}
    extern "C" fn event(_: *mut cmf_wp2_app::Event, _: u32) -> bool {
        false
    }
    extern "C" fn motor(_: u16, _: u16) -> i32 {
        0
    }
    extern "C" fn now() -> u32 {
        NOW.load(Ordering::SeqCst)
    }
    extern "C" fn exit(_: i32) -> ! {
        panic!("unexpected exit")
    }
    extern "C" fn send(_: *const u8, _: usize) -> i32 {
        0
    }
    extern "C" fn recv(_: *mut u8, _: usize) -> i32 {
        0
    }
    extern "C" fn time(_: *mut cmf_wp2_app::Time) -> i32 {
        -22
    }
    extern "C" fn battery() -> i32 {
        70
    }
    extern "C" fn screen(_: bool) -> i32 {
        0
    }
    extern "C" fn back(_: bool) {}
    extern "C" fn submit(ptr: *const u8, len: usize) -> i32 {
        let b = unsafe { core::slice::from_raw_parts(ptr, len) };
        if b.len() > 4 && b[0] == 0x18 && b[4] == 2 {
            WRITES.fetch_add(1, Ordering::SeqCst);
            let asked = u32::from_le_bytes(b[b.len() - 4..].try_into().unwrap()) as usize;
            let took = asked.min(LIMIT.load(Ordering::SeqCst)) & !1;
            BYTES.fetch_add(took, Ordering::SeqCst);
            return took as i32;
        }
        0
    }

    fn api() -> Api {
        Api {
            abi: 1,
            abi_minor: 3,
            width: 466,
            height: 466,
            fill_rect: rect,
            draw_text: text,
            present,
            next_event: event,
            motor,
            millis: now,
            exit,
            send_msg: send,
            recv_msg: recv,
            load_data: recv,
            save_data: send,
            get_time: time,
            get_battery: battery,
            screen_on: screen,
            lv_submit: submit,
            own_back: back,
        }
    }

    fn setup() -> (Api, Stream) {
        NOW.store(1, Ordering::SeqCst);
        WRITES.store(0, Ordering::SeqCst);
        BYTES.store(0, Ordering::SeqCst);
        LIMIT.store(usize::MAX, Ordering::SeqCst);
        let api = api();
        let mut s = Stream::new();
        s.open(&api, 8, false);
        (api, s)
    }
    #[test]
    fn a_refill_has_its_own_timeout() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        for i in 0..PREBUF {
            s.block(&api, i as u16, &[0; 122]);
        }
        assert!(s.started);
        assert_eq!(s.count, 0);
        let before = BYTES.load(Ordering::SeqCst);
        NOW.store(10_000, Ordering::SeqCst);
        s.block(&api, PREBUF as u16, &[0; 122]);
        assert_eq!(BYTES.load(Ordering::SeqCst), before);
        NOW.store(10_000 + START_MS - 1, Ordering::SeqCst);
        s.pump(&api);
        assert_eq!(BYTES.load(Ordering::SeqCst), before);
        NOW.store(10_000 + START_MS, Ordering::SeqCst);
        s.pump(&api);
        assert_eq!(BYTES.load(Ordering::SeqCst), before + 476);
    }
    #[test]
    fn retries_and_wrap_do_not_duplicate_samples() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        for seq in [65534, 65534, 65535, 0, 0, 65535, 1] {
            s.block(&api, seq, &[0; 122]);
        }
        assert_eq!(s.count, 4);
        assert_eq!(s.next_seq, Some(2));
        NOW.store(8001, Ordering::SeqCst);
        s.pump(&api);
        assert_eq!(BYTES.load(Ordering::SeqCst), 4 * 476);
    }
    #[test]
    fn missing_blocks_preserve_sample_duration_and_reprime_large_gaps() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        s.block(&api, 0, &[0; 122]);
        s.block(&api, 3, &[0; 122]);
        assert_eq!(s.count, 4);
        NOW.store(8001, Ordering::SeqCst);
        s.pump(&api);
        assert_eq!(BYTES.load(Ordering::SeqCst), 4 * 476);
        s.block(&api, 100, &[0; 122]);
        assert_eq!(s.count, 1);
        assert!(!s.started);
        assert_eq!(s.next_seq, Some(101));
        s.stop(&api);
        s.open(&api, 8, false);
        assert_eq!(s.next_seq, None);
    }
    #[test]
    fn partial_pcm_writes_survive_backpressure() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        LIMIT.store(0, Ordering::SeqCst);
        for seq in 0..PREBUF {
            s.block(&api, seq as u16, &[0; 122]);
        }
        assert_eq!(BYTES.load(Ordering::SeqCst), 0);
        LIMIT.store(100, Ordering::SeqCst);
        s.pump(&api);
        assert_eq!(BYTES.load(Ordering::SeqCst), PREBUF * 476);
        assert_eq!(s.pcm_off, s.pcm_len);
        assert_eq!(s.count, 0);
    }
    #[test]
    fn bad_headers_and_full_rings_do_not_advance_sequence() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        s.block(&api, 0, &[0, 0, 89, 0]);
        assert_eq!(s.next_seq, None);
        LIMIT.store(0, Ordering::SeqCst);
        for seq in 0..RING + 1 {
            s.block(&api, seq as u16, &[0; 122]);
        }
        assert_eq!(s.count, RING);
        assert_eq!(s.next_seq, Some((RING + 1) as u16));
        s.block(&api, (RING + 1) as u16, &[0; 122]);
        assert_eq!(s.next_seq, Some((RING + 1) as u16));
    }
    #[test]
    fn a_lost_block_fades_out_and_the_following_block_fades_in() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        let mut block = [0u8; 122];
        block[..2].copy_from_slice(&2000i16.to_le_bytes());
        LIMIT.store(0, Ordering::SeqCst);
        s.block(&api, 0, &block);
        s.block(&api, 2, &block);
        NOW.store(8001, Ordering::SeqCst);
        s.pump(&api);
        // The loader is blocked on the first real block. Advance its accepted-byte
        // position to inspect each following decoded block separately.
        s.pcm_off = s.pcm_len;
        s.pump(&api);
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        assert!(samples[0] > 1900 && samples[0] < 2000);
        assert_eq!(samples[237], 0);
        assert!(samples[..238].windows(2).all(|pair| pair[0] >= pair[1]));
        s.pcm_off = s.pcm_len;
        s.pump(&api);
        let samples = unsafe { &*core::ptr::addr_of!(SAMPLES) };
        assert_eq!(samples[0], 62);
        assert_eq!(samples[31], 2000);
        assert_eq!(samples[237], 2000);
    }
    #[test]
    fn seek_drops_pending_pcm_and_preserves_volume() {
        let _guard = BUFFERS.lock().unwrap();
        let (api, mut s) = setup();
        s.set_volume(65);
        LIMIT.store(0, Ordering::SeqCst);
        for i in 0..PREBUF {
            s.block(&api, i as u16, &[0; 122]);
        }
        assert!(s.waiting());
        s.open(&api, 8, false);
        assert!(!s.waiting());
        assert_eq!(s.volume(), 65);
        assert_eq!(s.gain, 0);
        s.block(&api, 0, &[0; 122]);
        assert_eq!(s.next_seq, Some(1));
    }

    #[test]
    fn custom_bands_change_gain_and_limit_peaks() {
        let _guard = BUFFERS.lock().unwrap();
        let (_, mut s) = setup();
        s.set_volume(100);
        for (i, hz) in [170, 380, 1150, 1900, 2700].into_iter().enumerate() {
            let mut peaks = [0; 3];
            for (j, step) in [0, 9, 18].into_iter().enumerate() {
                s.custom = [9; 5];
                s.custom[i] = step;
                s.set_eq(4);
                for n in 0..800 {
                    let x = (2000.0
                        * (n as f64 * hz as f64 * core::f64::consts::TAU / 8000.0).sin())
                        as i32;
                    let y = s.equalize(x);
                    if n > 400 {
                        peaks[j] = peaks[j].max(y.abs());
                    }
                }
            }
            std::println!("band {hz} peaks {peaks:?}");
            assert!(peaks[0] < 900 && peaks[1] == 2000 && peaks[2] > 5200);
        }
        s.custom = [18; 5];
        s.set_eq(4);
        for chunk in 0..40 {
            let input = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
            for (i, v) in input.iter_mut().enumerate() {
                *v = if (i + chunk) % 3 == 0 {
                    i16::MAX
                } else {
                    i16::MIN
                };
            }
            s.copy(238);
            let out = unsafe { &*core::ptr::addr_of!(OUT) };
            assert!(out[..238].iter().all(|v| v.unsigned_abs() <= 11500));
        }
    }
    #[test]
    fn measured_volume_and_eq() {
        let _guard = BUFFERS.lock().unwrap();
        let (_, mut s) = setup();
        for preset in 0..8 {
            for hz in [395, 1000, 2800] {
                s.set_eq(preset);
                let mut last = -1;
                for volume in (0..=100).step_by(5) {
                    s.set_volume(volume);
                    let input = unsafe { &mut *core::ptr::addr_of_mut!(SAMPLES) };
                    for (i, v) in input.iter_mut().enumerate() {
                        *v = (8000.0
                            * (i as f64 * hz as f64 * core::f64::consts::TAU / 8000.0).sin())
                            as i16;
                    }
                    s.copy(238);
                    let out = unsafe { &*core::ptr::addr_of!(OUT) };
                    let peak = out[64..238]
                        .iter()
                        .map(|v| i32::from(*v).abs())
                        .max()
                        .unwrap();
                    if volume == 0 {
                        assert_eq!(peak, 0);
                    }
                    assert!(peak > last);
                    last = peak;
                    if volume % 25 == 0 && hz == 1000 {
                        std::println!("eq={preset} vol={volume} peak={peak}");
                    }
                    if volume == 100 {
                        std::println!("eq={preset} hz={hz} peak={peak}");
                    }
                }
                unsafe {
                    (*core::ptr::addr_of_mut!(SAMPLES)).fill(30000);
                }
                s.copy(238);
                let out = unsafe { &*core::ptr::addr_of!(OUT) };
                if preset != 0 {
                    assert!(out[..238].iter().all(|v| v.unsigned_abs() < 14300));
                }
            }
        }
    }

    #[test]
    fn volume_ramps_to_exact_mute_and_back() {
        let _guard = BUFFERS.lock().unwrap();
        let (_, mut s) = setup();
        unsafe { (*core::ptr::addr_of_mut!(SAMPLES)).fill(8000) };
        s.copy(238);
        assert_eq!(s.gain, 32768);
        s.set_volume(0);
        s.copy(238);
        let out = unsafe { &*core::ptr::addr_of!(OUT) };
        assert!(out[0] > 7000);
        assert!(out[31..238].iter().all(|&x| x == 0));
        s.set_volume(50);
        s.copy(238);
        assert_eq!(s.gain, 8192);
    }
}
