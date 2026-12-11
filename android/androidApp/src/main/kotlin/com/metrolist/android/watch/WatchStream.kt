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
 * The phone stays the source: [WatchAudioTap] copies the player's PCM, this turns it into 8 kHz IMA ADPCM with the
 * tuning the SDK measured on a real watch, and sends one block as soon as it is made.
 *
 * There is no flow control, and that is on purpose: this is what the working Watch Music app does. The phone taps its
 * own player, so it produces at 1x and cannot outrun the link; a credit frame per block only took a frame back for
 * every block forward, and the frames it did not get were the blocks that played late. The watch is the buffer: it
 * keeps 5 s of blocks in arrival order and starts its speaker only when they are all there.
 *
 * Blocks go out in the order they are made, one frame at a time, each waiting for the watch's status: the sender
 * Watch Menu 2 uses. The queue here is only what the link has not taken yet; when it overflows, the newest block is
 * dropped, because the watch's ring is already as far ahead as it can be.
 */
internal class WatchStream(
    /** Writes one frame to the link and waits for its status, as Watch Menu 2's host does; false on a dead link. */
    private val send: suspend (ByteArray) -> Boolean,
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

    @Volatile
    private var stopping = false

    /**
     * 0..=1, from the watch's crown. The watch applies it to its own samples (squared, so its steps sound even);
     * scaling here as well would square the level twice and make the last half of the crown's travel nearly silent.
     */
    @Volatile
    var volume: Float = 1f

    /** How many blocks have been given a frame. It keeps counting across a restart, so the watch's `next` still fits. */
    @Volatile
    private var sent = 0

    @Volatile
    var running: Boolean = false
        private set

    /** The loop had nothing to hand over this pass: the link is the only thing that can move the stream now. */
    @Volatile
    private var idle = false

    /**
     * The loop is waiting for the link, not for the watch: the watch's own frames (a stop, the crown) only reach the
     * phone on a frame the phone sends (`docs/abi-1.1.md`, "Data channel"), so the service sends a PING while this is
     * true. A healthy stream needs none: its block frames carry the watch's frames back.
     */
    fun idle(): Boolean = running && idle

    /**
     * The watch asked for its speaker and has not been let go since. A stopped stream must not come back from a
     * stray frame: an open speaker's watch keeps sending, so a stop that the next frame undoes would leave the sound
     * on the watch after the user moved it to the phone.
     */
    @Volatile
    private var armed = false

    /**
     * The phone wants its sound on the watch's speaker: open it (`M1o`) and start at block 0. The service calls this
     * when the user picks the watch, and again when a paused song starts playing on it.
     */
    fun open() {
        stop()
        armed = true
        sent = 0
        start(openRequest = true)
    }

    /**
     * The watch answered `M1o` with `M1R`: its speaker is open and its ring starts at block 0. That answer is not an
     * invitation to open the speaker again - opening sends `M1o`, the watch answers `M1R`, and the two would tear the
     * speaker down and rebuild it for ever, a few blocks at a time. So a running loop ignores it; a loop that is not
     * running (a fresh watch app on a link that was already streaming) starts here, into the ring the watch just made.
     */
    fun ready() {
        if (running) return
        armed = true
        sent = 0
        start(openRequest = false)
    }

    private fun start(openRequest: Boolean) {
        generation++
        val mine = generation
        running = true
        stopping = false
        idle = false
        drain()
        WatchAudioTap.clear()
        WatchAudioTap.enabled = true
        job =
            scope.launch {
                try {
                    run(openRequest)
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
                            // The phone's sink was unmuted for it: a stray frame must not restart into double audio.
                            armed = false
                            Log.w(TAG, "watch stream ended on its own after $sent blocks")
                            onStopped()
                        }
                    }
                }
            }
    }

    private suspend fun run(openRequest: Boolean) = coroutineScope {
        var codec = WatchAudioCodec.Encoder()
        var downmixer: WatchDownmixer? = null
        var rate = 0
        var channels = 0
        val pcm = ShortArray(CHUNK_SAMPLES)
        val mono = ShortArray(CHUNK_SAMPLES)
        val tail = ShortArray(WatchAudioCodec.BLOCK_SAMPLES * TAIL_BLOCKS)
        var tailCount = 0
        // A block the link would not take this pass; it keeps its place at the head of the queue.
        var pending: ByteArray? = null
        if (openRequest) send(WatchProtocol.audioOpen(WatchAudioCodec.LINK_KHZ, upsample = false))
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
                        tail[tailCount++] = mono[i]
                    }
                    while (tailCount >= WatchAudioCodec.BLOCK_SAMPLES) {
                        val block = WatchAudioCodec.block(codec, tail, WatchAudioCodec.BLOCK_SAMPLES)
                        tail.copyInto(tail, 0, WatchAudioCodec.BLOCK_SAMPLES, tailCount)
                        tailCount -= WatchAudioCodec.BLOCK_SAMPLES
                        enqueue(block)
                    }
                }
            }
            // One block at a time, each waiting for the watch's status, as Watch Menu 2's host sends: the watch's
            // ring is the buffer, and a block that could not be written keeps its place instead of being lost.
            var handed = 0
            while (true) {
                val block = pending ?: queue.tryReceive().getOrNull() ?: break
                if (!send(WatchProtocol.audioBlock(sent, block))) {
                    pending = block
                    delay(RETRY_MS)
                    break
                }
                pending = null
                sent++
                handed++
            }
            idle = handed == 0 && pending == null
            delay(STEP_MS)
        }
        // The page changed under the stream: nothing new is handed over; the link plays out what it has.
    }

    /**
     * One more block. A full queue drops the new block: the watch's ring is already as far ahead of its speaker as it
     * can be, so the newest sound is the one that has to go.
     */
    private fun enqueue(block: ByteArray) {
        if (queue.trySend(block).isSuccess) return
        Log.w(TAG, "watch stream dropped a block: the link is behind by $MAX_QUEUED blocks")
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
        idle = false
        WatchAudioTap.enabled = false
        WatchAudioTap.clear()
        drain()
    }

    private companion object {
        const val TAG = "MetrolistWatch"

        /** How often the loop looks at the tap and the link. */
        const val STEP_MS = 8L

        /** How long the loop waits before it tries a block the link could not take again. */
        const val RETRY_MS = 20L

        /**
         * Samples read from the tap at a time: 8192 shorts is about 93 ms of 44.1 kHz stereo, far more than one
         * iteration produces, and small enough that the resampler's output always fits `tail`.
         */
        const val CHUNK_SAMPLES = 8_192

        /** Room for a read's worth of resampled samples, in blocks of 30 ms. */
        const val TAIL_BLOCKS = 16

        /**
         * Blocks waiting for the link: 5.5 s, the watch's whole ring. A slow patch of the link must not throw a block
         * away - a dropped block is a hole the watch hears as a click - and the watch's ring is deep enough to take
         * this much at once, so the queue can hold a whole stall and hand it over when the link comes back.
         */
        const val MAX_QUEUED = 184
    }
}
