/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Streams the phone's own player to the watch's speaker.
 *
 * The phone stays the source: [WatchAudioTap] copies the player's PCM, this turns it into 10.67 kHz IMA ADPCM with the
 * tuning the SDK measured on a real watch, and sends one block per credit the watch reports (`M1F next room`). The
 * watch's 6 KiB queue is the buffer, so the stream follows the watch's DAC clock rather than the link's speed.
 *
 * The sequence never rewinds: the watch accepts a block that is ahead of what it wanted (one lost frame costs one
 * click), so a backlog can be trimmed from the front instead of growing forever.
 */
internal class WatchStream(
    private val send: suspend (ByteArray) -> Unit,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var job: Job? = null

    /** Blocks waiting for credit, oldest first; only the stream coroutine touches it. */
    private val queue = ArrayDeque<ByteArray>()

    /** The block index one past what the watch allows (absolute, unwrapped). */
    @Volatile
    private var allowed = 0

    @Volatile
    private var stopping = false

    /** 0..=1, from the watch's crown. */
    @Volatile
    var volume: Float = 1f

    /** How many blocks have been handed to the channel. */
    private var sent = 0

    @Volatile
    var running: Boolean = false
        private set

    /** The watch opened its speaker (`M1R`, or a fresh app on a link that was already streaming): start at block 0. */
    fun ready() {
        stop()
        start()
    }

    /**
     * `M1F next room`: the watch has taken blocks up to `next` and fits `room` more. `next` is its u16, unwrapped
     * against what has already gone out.
     */
    fun credit(
        next: Int,
        room: Int,
    ) {
        val base = sent
        val ahead = (next - base) and 0xFFFF
        // A next far behind is a stale u16 from before a restart: it cannot ask for a rewind.
        if (ahead > 0x8000) return
        val absolute = base + ahead
        val limit = absolute + room
        if (limit > allowed) allowed = limit
        if (!running) start()
    }

    private fun start() {
        running = true
        stopping = false
        sent = 0
        allowed = 0
        queue.clear()
        WatchAudioTap.clear()
        WatchAudioTap.enabled = true
        job =
            scope.launch {
                var codec = WatchAudioCodec.Encoder()
                var downmixer: WatchDownmixer? = null
                var rate = 0
                var channels = 0
                val pcm = ShortArray(16_384)
                val mono = ShortArray(8_192)
                val tail = ShortArray(WatchAudioCodec.BLOCK_SAMPLES * 8)
                var tailCount = 0
                try {
                    send(WatchProtocol.audioOpen(WatchAudioCodec.PLAY_RATE / 1000, upsample = true))
                    while (isActive && !stopping) {
                        val tapRate = WatchAudioTap.sampleRate
                        val tapChannels = WatchAudioTap.channels
                        if (tapRate > 0 && tapChannels > 0 && (tapRate != rate || tapChannels != channels)) {
                            rate = tapRate
                            channels = tapChannels
                            downmixer = WatchDownmixer(rate)
                            codec = WatchAudioCodec.Encoder()
                            tailCount = 0
                        }
                        val mixer = downmixer
                        if (mixer != null) {
                            val n = WatchAudioTap.read(pcm)
                            if (n > 0) {
                                val produced = mixer.process(pcm, n / channels, channels, mono)
                                for (i in 0 until produced) {
                                    if (tailCount >= tail.size) break
                                    val scaled = (mono[i] * volume).toInt().coerceIn(-32768, 32767)
                                    tail[tailCount++] = scaled.toShort()
                                }
                                while (tailCount >= WatchAudioCodec.BLOCK_SAMPLES) {
                                    val block = WatchAudioCodec.block(codec, tail, WatchAudioCodec.BLOCK_SAMPLES)
                                    tail.copyInto(tail, 0, WatchAudioCodec.BLOCK_SAMPLES, tailCount)
                                    tailCount -= WatchAudioCodec.BLOCK_SAMPLES
                                    // About a second and a half unanswered: the link has stalled, and a buffer
                                    // that only grows would put the sound minutes behind the song.
                                    if (queue.size > 64) {
                                        queue.removeFirst()
                                        sent++
                                    }
                                    queue.addLast(block)
                                }
                            }
                        }
                        while (queue.isNotEmpty() && sent < allowed) {
                            val block = queue.removeFirst()
                            send(WatchProtocol.audioBlock(sent and 0xFFFF, block))
                            sent++
                        }
                        delay(10)
                    }
                } finally {
                    WatchAudioTap.enabled = false
                    WatchAudioTap.clear()
                    running = false
                }
            }
    }

    fun stop() {
        stopping = true
        job?.cancel()
        job = null
        running = false
        WatchAudioTap.enabled = false
        WatchAudioTap.clear()
        queue.clear()
    }
}
