/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin

/**
 * The phone's side of the watch's speaker: what the source audio is turned into before it goes over the app channel.
 *
 * The watch app decodes `M1a` IMA ADPCM blocks to 16-bit mono PCM and writes them through the loader's audio API.
 * The link rate is 8 kHz: 4,000 bytes/s of ADPCM codes, plus block headers, M1 framing and transport overhead.
 * Each block contains 238 samples, or 29.75 ms at that rate.
 *
 * Leave the speaker's low-mid boost to the watch. Filter bass before encoding to reduce
 * excursion and avoid driving the ADPCM limiter on bass-heavy tracks.
 *
 * Nothing here touches Android: the encoder, the resampler and the tuning are plain Kotlin, covered by host tests.
 */
internal object WatchAudioCodec {
    /** The rate the watch's DAC runs at. */
    const val PLAY_RATE = 16_000

    /** The rate that goes over the link, in kHz: what the watch's speaker is opened at. */
    const val LINK_KHZ = 8

    /** The rate that goes over the link. */
    const val LINK_RATE = LINK_KHZ * 1_000

    /** Samples in one block: two per code, and the block carries [WatchProtocol.STREAM_CODES] codes. */
    const val BLOCK_SAMPLES = WatchProtocol.STREAM_CODES * 2

    private val STEPS =
        intArrayOf(
            7,
            8,
            9,
            10,
            11,
            12,
            13,
            14,
            16,
            17,
            19,
            21,
            23,
            25,
            28,
            31,
            34,
            37,
            41,
            45,
            50,
            55,
            60,
            66,
            73,
            80,
            88,
            97,
            107,
            118,
            130,
            143,
            157,
            173,
            190,
            209,
            230,
            253,
            279,
            307,
            337,
            371,
            408,
            449,
            494,
            544,
            598,
            658,
            724,
            796,
            876,
            963,
            1060,
            1166,
            1282,
            1411,
            1552,
            1707,
            1878,
            2066,
            2272,
            2499,
            2749,
            3024,
            3327,
            3660,
            4026,
            4428,
            4871,
            5358,
            5894,
            6484,
            7132,
            7845,
            8630,
            9493,
            10442,
            11487,
            12635,
            13899,
            15289,
            16818,
            18500,
            20350,
            22385,
            24623,
            27086,
            29794,
            32767,
        )
    private val INDEX = intArrayOf(-1, -1, -1, -1, 2, 4, 6, 8)

    /** The standard IMA/DVI encoder, the same state the watch's decoder keeps (block headers carry it). */
    class Encoder {
        var predictor: Int = 0
            private set
        var index: Int = 0
            private set

        fun encode(sample: Int): Int {
            val step = STEPS[index]
            var diff = sample - predictor
            var code = 0
            if (diff < 0) {
                code = 8
                diff = -diff
            }
            var s = step
            var bit = 4
            while (bit > 0) {
                if (diff >= s) {
                    code = code or bit
                    diff -= s
                }
                s = s shr 1
                bit = bit shr 1
            }
            decode(code)
            return code
        }

        /** Moves the state exactly as the watch's decoder does, so the two never drift apart. */
        private fun decode(code: Int) {
            val step = STEPS[index]
            var diff = step shr 3
            if (code and 4 != 0) diff += step
            if (code and 2 != 0) diff += step shr 1
            if (code and 1 != 0) diff += step shr 2
            val p = predictor + if (code and 8 != 0) -diff else diff
            predictor = p.coerceIn(-32768, 32767)
            index = (index + INDEX[code and 7]).coerceIn(0, 88)
        }

        fun reset() {
            predictor = 0
            index = 0
        }
    }

    /**
     * One block: predictor i16 LE, the index, then the codes, low nibble first. The block carries its own start state,
     * so each block decodes independently of earlier blocks (29.75 ms at 8 kHz).
     */
    fun block(
        encoder: Encoder,
        samples: ShortArray,
        count: Int,
    ): ByteArray {
        val codes = minOf(count, BLOCK_SAMPLES) / 2
        val out = ByteArray(3 + codes)
        out[0] = (encoder.predictor and 0xFF).toByte()
        out[1] = ((encoder.predictor shr 8) and 0xFF).toByte()
        out[2] = encoder.index.toByte()
        for (i in 0 until codes) {
            val low = encoder.encode(samples[2 * i].toInt())
            val high = encoder.encode(samples[2 * i + 1].toInt())
            out[3 + i] = (low or (high shl 4)).toByte()
        }
        return out
    }
}

/** One second-order section, in doubles: the phone has a floating point unit and no size budget to speak of. */
internal class Biquad(
    b0: Double,
    b1: Double,
    b2: Double,
    a1: Double,
    a2: Double,
) {
    private val b0 = b0
    private val b1 = b1
    private val b2 = b2
    private val a1 = a1
    private val a2 = a2
    private var x1 = 0.0
    private var x2 = 0.0
    private var y1 = 0.0
    private var y2 = 0.0

    fun run(x: Double): Double {
        val y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x2 = x1
        x1 = x
        y2 = y1
        y1 = y
        return y
    }

    companion object {
        /** An RBJ low-pass at `hz` for `rate`, in two sections for a 4th-order Butterworth. */
        fun lowPass(
            rate: Int,
            hz: Double,
        ): Array<Biquad> {
            val w0 = 2.0 * Math.PI * hz / rate
            val cosw = cos(w0)
            val sinw = sin(w0)
            return doubleArrayOf(0.54119610, 1.30656296)
                .map { q ->
                    val alpha = sinw / (2.0 * q)
                    val b0 = (1.0 - cosw) / 2.0
                    val b1 = 1.0 - cosw
                    val b2 = b0
                    val a0 = 1.0 + alpha
                    val a1 = -2.0 * cosw
                    val a2 = 1.0 - alpha
                    Biquad(b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
                }.toTypedArray()
        }

        /** A peaking section: `gainDb` at `hz`, `q` wide. */
        fun peak(
            rate: Int,
            hz: Double,
            gainDb: Double,
            q: Double,
        ): Biquad {
            val a = Math.pow(10.0, gainDb / 40.0)
            val w0 = 2.0 * Math.PI * hz / rate
            val alpha = sin(w0) / (2.0 * q)
            val cosw = cos(w0)
            val a0 = 1.0 + alpha / a
            return Biquad((1.0 + alpha * a) / a0, (-2.0 * cosw) / a0, (1.0 - alpha * a) / a0, (-2.0 * cosw) / a0, (1.0 - alpha / a) / a0)
        }

        /** The bass cut the tuning uses: an RBJ high-pass, second order. */
        fun highPass(
            rate: Int,
            hz: Double,
        ): Biquad {
            val w0 = 2.0 * Math.PI * hz / rate
            val cosw = cos(w0)
            val sinw = sin(w0)
            val alpha = sinw / (2.0 * 0.7071)
            val a0 = 1.0 + alpha
            return Biquad(
                (1.0 + cosw) / 2.0 / a0,
                -(1.0 + cosw) / a0,
                (1.0 + cosw) / 2.0 / a0,
                (-2.0 * cosw) / a0,
                (1.0 - alpha) / a0,
            )
        }

        /** A high shelf: `gainDb` from `hz` up. */
        fun highShelf(
            rate: Int,
            hz: Double,
            gainDb: Double,
        ): Biquad {
            val a = Math.pow(10.0, gainDb / 40.0)
            val w0 = 2.0 * Math.PI * hz / rate
            val cosw = cos(w0)
            val sinw = sin(w0)
            val alpha = sinw / 2.0 * Math.sqrt(2.0)
            val twoSqrtAAlpha = 2.0 * Math.sqrt(a) * alpha
            val a0 = (a + 1.0) - (a - 1.0) * cosw + twoSqrtAAlpha
            val b0 = a * ((a + 1.0) + (a - 1.0) * cosw + twoSqrtAAlpha)
            val b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cosw)
            val b2 = a * ((a + 1.0) + (a - 1.0) * cosw - twoSqrtAAlpha)
            val a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cosw)
            val a2 = (a + 1.0) - (a - 1.0) * cosw - twoSqrtAAlpha
            return Biquad(b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
        }
    }
}

/**
 * The phone's PCM at its own rate, mono, at [WatchAudioCodec.LINK_RATE].
 *
 * Downmixes the player's channels, shapes the band the watch's speaker cannot play (the tuning `speaker-tuning.md`
 * measured), and interpolates to the link's rate. It keeps its state across buffers, so the stream has no seam at a
 * buffer boundary.
 */
internal class WatchDownmixer(
    private val sourceRate: Int,
) {
    private val inputLowPass = Biquad.lowPass(sourceRate, 3_400.0)
    private val cut = Biquad.highPass(sourceRate, 225.0)
    private val dip = Biquad.peak(sourceRate, 900.0, -5.0, 0.8)
    private val top = Biquad.highShelf(sourceRate, 2_800.0, -4.0)
    private val step = sourceRate.toDouble() / WatchAudioCodec.LINK_RATE

    /** Where the next output falls between `previous` and the sample being read, in source samples. */
    private var phase = 0.0
    private var previous = 0.0
    private var primed = false

    /**
     * `input` is interleaved 16-bit PCM: `frames` frames of `channels`. Appends the resampled mono samples to `out`
     * and returns how many.
     */
    fun process(
        input: ShortArray,
        frames: Int,
        channels: Int,
        out: ShortArray,
    ): Int {
        var n = 0
        for (f in 0 until frames) {
            var mono = 0.0
            for (c in 0 until channels) {
                val at = f * channels + c
                if (at >= input.size) break
                mono += input[at].toInt()
            }
            mono /= channels.toDouble()
            var s = mono
            for (b in inputLowPass) s = b.run(s)
            s = cut.run(s)
            s = dip.run(s)
            s = top.run(s)
            // Lift quiet material by 3 dB. A soft knee keeps the old half-scale peak ceiling.
            s *= 0.70710678
            val excess = abs(s) - 12_288.0
            if (excess > 0) {
                val limited = 12_288.0 + 4_096.0 * excess / (4_096.0 + excess)
                s = if (s < 0) -limited else limited
            }
            if (!primed) {
                previous = s
                primed = true
                continue
            }
            // Linear interpolation across the (previous, s) interval, at the link's rate. `phase` carries the
            // fraction the interval ends on into the next one, so a buffer boundary is not a seam.
            var p = phase
            var wrote = 0
            while (p < 1.0 && n < out.size) {
                val value = previous + (s - previous) * p
                out[n++] = value.coerceIn(-32768.0, 32767.0).toInt().toShort()
                p += step
                wrote++
            }
            phase = if (n < out.size) p - 1.0 else 1.0
            previous = s
            if (wrote == 0 && n >= out.size) break
        }
        return n
    }

    fun reset() {
        phase = 0.0
        primed = false
        previous = 0.0
    }
}
