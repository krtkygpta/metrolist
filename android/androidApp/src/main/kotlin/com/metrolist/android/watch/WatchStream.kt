/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import android.util.Log
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Streams the phone's own player to the watch's speaker.
 *
 * The phone stays the source: [WatchAudioTap] copies the player's PCM, this turns it into 10.67 kHz IMA ADPCM with the
 * tuning the SDK measured on a real watch, and sends it one block per credit the watch reports (`M1F next room`). The
 * watch's 6 KiB queue is the buffer, so the stream follows the watch's DAC clock rather than the link's speed.
 *
 * Blocks are *pipelined*: [WINDOW] frames are in flight at once instead of one per round trip. A real link carried
 * 0.68x of a 16 kHz stream when the host waited for each answer (`docs/speaker-tuning.md`), which is barely 1x of the
 * 10.67 kHz this sends - a stream that stalls for want of a few frames. The watch accepts a block that is ahead of
 * what it wanted (one lost frame costs one click and not the stream), so the numbers never have to rewind.
 */
internal class WatchStream(
    private val send: suspend (ByteArray) -> Unit,
    /** The stream ended without being asked to (a dead link): whatever muted the phone's sink for it is undone. */
    private val onStopped: () -> Unit = {},
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var job: Job? = null

    /** Which run of the loop this is: a job that ends late must not tidy up the run that replaced it. */
    private var generation = 0

    /**
     * Blocks waiting for a frame, oldest first, at most [MAX_QUEUED]. A channel and not a deque: the link thread
     * stops and restarts the stream, and a deque cleared under the loop is a crash of its own.
     */
    private val queue = Channel<ByteArray>(MAX_QUEUED)

    /** The block index one past what the watch allows (absolute, unwrapped). */
    @Volatile
    private var allowed = 0

    @Volatile
    private var stopping = false

    /** 0..=1, from the watch's crown. */
    @Volatile
    var volume: Float = 1f

    /** How many blocks have been given a frame. It keeps counting across a restart, so the watch's `next` still fits. */
    @Volatile
    private var sent = 0

    @Volatile
    var running: Boolean = false
        private set

    /**
     * The watch asked for its speaker and has not been let go since. A stopped stream must not come back from a
     * credit: an open speaker's watch reports credit every 250 ms, so a stop that the next credit undoes would leave
     * the sound on the watch after the user moved it to the phone.
     */
    @Volatile
    private var armed = false

    /** The watch opened its speaker (`M1R`, or a fresh app on a link that was already streaming): start at block 0. */
    fun ready() {
        stop()
        armed = true
        sent = 0
        allowed = 0
        start()
    }

    /**
     * `M1F next room`: the watch has taken blocks up to `next` and fits `room` more. `next` is its u16, unwrapped
     * against what has already gone out - including the few frames still in flight, which is why it may be a little
     * behind and never a lot.
     */
    fun credit(
        next: Int,
        room: Int,
    ) {
        // A speaker nobody asked for (the phone moved the sound elsewhere): its credit is not an invitation.
        if (!armed) return
        val base = sent
        // Signed, so a `next` a couple of blocks behind the frames in flight is still this stream's.
        val ahead = ((next - base + 0x8000) and 0xFFFF) - 0x8000
        // Far behind is a stale u16 from before a restart: it cannot ask for a rewind.
        if (ahead < -WINDOW - 1) return
        val limit = base + ahead + room
        if (limit > allowed) allowed = limit
        // A loop that stopped on its own carries on where the watch is, not from block 0.
        if (!running) start()
    }

    private fun start() {
        generation++
        val mine = generation
        running = true
        stopping = false
        drain()
        WatchAudioTap.clear()
        WatchAudioTap.enabled = true
        job =
            scope.launch {
                try {
                    run()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    // The link went away under the stream. That is not worth the app: the service reconnects and the
                    // watch asks for its speaker again.
                    Log.w(TAG, "watch stream stopped", error)
                } finally {
                    if (mine == generation) {
                        WatchAudioTap.enabled = false
                        WatchAudioTap.clear()
                        running = false
                        if (!stopping) {
                            // The phone's sink was unmuted for it: a credit must not restart into double audio.
                            armed = false
                            Log.w(TAG, "watch stream ended on its own after $sent blocks")
                            onStopped()
                        }
                    }
                }
            }
    }

    private suspend fun run() = coroutineScope {
        var codec = WatchAudioCodec.Encoder()
        var downmixer: WatchDownmixer? = null
        var rate = 0
        var channels = 0
        val pcm = ShortArray(CHUNK_SAMPLES)
        val mono = ShortArray(CHUNK_SAMPLES)
        val tail = ShortArray(WatchAudioCodec.BLOCK_SAMPLES * TAIL_BLOCKS)
        var tailCount = 0
        val flight = ArrayList<Job>(WINDOW)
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
            if (mixer != null && channels > 0) {
                val n = WatchAudioTap.read(pcm)
                if (n > 0) {
                    val produced = mixer.process(pcm, n / channels, channels, mono)
                    val kept = produced.coerceAtMost(tail.size - tailCount)
                    if (kept < produced) Log.w(TAG, "watch stream dropped ${produced - kept} samples")
                    for (i in 0 until kept) {
                        val scaled = (mono[i] * volume).toInt().coerceIn(-32768, 32767)
                        tail[tailCount++] = scaled.toShort()
                    }
                    while (tailCount >= WatchAudioCodec.BLOCK_SAMPLES) {
                        val block = WatchAudioCodec.block(codec, tail, WatchAudioCodec.BLOCK_SAMPLES)
                        tail.copyInto(tail, 0, WatchAudioCodec.BLOCK_SAMPLES, tailCount)
                        tailCount -= WatchAudioCodec.BLOCK_SAMPLES
                        enqueue(block)
                    }
                }
            }
            flight.removeAll { it.isCompleted }
            while (sent < allowed && flight.size < WINDOW) {
                val block = queue.tryReceive().getOrNull() ?: break
                val seq = sent
                sent++
                // One frame at a time would be a round trip per 22 ms of music; the window keeps the link busy.
                flight +=
                    launch {
                        runCatching { send(WatchProtocol.audioBlock(seq, block)) }
                            .onFailure { Log.w(TAG, "watch stream block $seq failed", it) }
                    }
            }
            delay(STEP_MS)
        }
        // The page changed under the stream: the frames already out are paced, nothing new is queued.
        flight.forEach { it.cancel() }
    }

    /** One more block; a full queue drops its oldest, so the sound follows the song instead of trailing it. */
    private fun enqueue(block: ByteArray) {
        if (queue.trySend(block).isSuccess) return
        // About a second and a half unanswered: the link has stalled, and a queue that only grows would put the sound
        // minutes behind. A dropped block leaves a gap the watch jumps on the next block that does arrive.
        queue.tryReceive()
        queue.trySend(block)
    }

    private fun drain() {
        while (queue.tryReceive().isSuccess) Unit
    }

    fun stop() {
        stopping = true
        armed = false
        // The job in flight is no longer this run: its cleanup must not reach the one that follows.
        generation++
        job?.cancel()
        job = null
        running = false
        WatchAudioTap.enabled = false
        WatchAudioTap.clear()
        drain()
    }

    private companion object {
        const val TAG = "MetrolistWatch"

        /** Frames in flight: the stub keeps four unanswered and drops a fifth. */
        const val WINDOW = 4

        /** How often the loop looks at the tap and the credits. */
        const val STEP_MS = 8L

        /**
         * Samples read from the tap at a time: 8192 shorts is about 93 ms of 44.1 kHz stereo, far more than one
         * iteration produces, and small enough that the resampler's output always fits `tail`.
         */
        const val CHUNK_SAMPLES = 8_192

        /** Room for a read's worth of resampled samples, in blocks of 22 ms. */
        const val TAIL_BLOCKS = 16

        /** Blocks waiting for the link: about a second and a half of audio. */
        const val MAX_QUEUED = 64
    }
}
