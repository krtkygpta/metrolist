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
 * tuning the SDK measured on a real watch, and sends it one block per credit the watch reports (`M1F next room`). The
 * watch's reorder ring plus its loader's 6 KiB queue is the buffer, so the stream follows the watch's DAC clock rather
 * than the link's speed.
 *
 * Blocks go out in the order they are made, and four frames stay unanswered at once (the stub drops a fifth).
 * [WatchChannel] writes them in submission order. The watch stores each block under its `seq` and plays them in that
 * order, so a frame that still arrives late is not a hole any more - and the credit counts the ring's free slots, not
 * the loader's, so about 2.8 s of sound stands between this loop and the speaker. The watch is the buffer because this
 * loop cannot be: it taps the player as it plays, at 1x, so it can never get ahead of the song by more than the sound it
 * has already produced. The SDK's own player (`sdk/examples/ytmusic`) keeps 7 s the same way from a file it can encode
 * faster than real time.
 */
internal class WatchStream(
    /** Hands one frame to the link in call order; false when the link cannot take it this pass. */
    private val send: (ByteArray) -> Boolean,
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

    /**
     * The watch asked for its speaker and has not been let go since. A stopped stream must not come back from a
     * credit: an open speaker's watch reports credit every 250 ms, so a stop that the next credit undoes would leave
     * the sound on the watch after the user moved it to the phone.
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
        allowed = 0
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
        allowed = 0
        start(openRequest = false)
    }

    /**
     * `M1F next room`: the watch plays block `next` next and has `room` free slots behind it in its ring. `next` is
     * its u16, unwrapped against what has already gone out: it is behind by however much the watch's ring holds, so
     * it is a credit for `next + room`, never a rewind.
     */
    fun credit(
        next: Int,
        room: Int,
    ) {
        // A speaker nobody asked for (the phone moved the sound elsewhere): its credit is not an invitation.
        if (!armed) return
        val base = sent
        // Signed, so a `next` a ring's worth of blocks behind the frames in flight is still this stream's.
        val ahead = ((next - base + 0x8000) and 0xFFFF) - 0x8000
        // Outside the ring plus the frames in flight is a stale u16 from before a restart: it cannot ask for a
        // rewind, and it cannot ask for a burst of a thousand blocks either.
        if (ahead < -AHEAD || ahead > AHEAD) return
        val limit = base + ahead + room
        if (limit > allowed) allowed = limit
        // A loop that stopped on its own carries on where the watch is, not from block 0. Its speaker is already
        // open (it just reported credit), so no `M1o` goes out.
        if (!running) start(openRequest = false)
    }

    private fun start(openRequest: Boolean) {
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
                            // The phone's sink was unmuted for it: a credit must not restart into double audio.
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
            while (sent < allowed) {
                val block = pending ?: queue.tryReceive().getOrNull() ?: break
                // Handed over from this one loop, so seq order is submission order and the link keeps it.
                if (!send(WatchProtocol.audioBlock(sent, block))) {
                    pending = block
                    break
                }
                pending = null
                sent++
            }
            delay(STEP_MS)
        }
        // The page changed under the stream: nothing new is handed over; the link plays out what it has.
    }

    /** One more block; a full queue drops its oldest, so the sound follows the song instead of trailing it. */
    private fun enqueue(block: ByteArray) {
        if (queue.trySend(block).isSuccess) return
        // About a second and a half unanswered: the link has stalled, and a queue that only grows would put the sound
        // minutes behind. A dropped block leaves a gap the watch jumps on the next block that does arrive.
        queue.tryReceive()
        queue.trySend(block)
        Log.w(TAG, "watch stream dropped its oldest block: the link is behind by $MAX_QUEUED blocks")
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

        /** App messages in flight: the stub keeps four unanswered and drops a fifth (see [WatchChannel]). */
        const val WINDOW = 4

        /** The blocks the watch's reorder ring holds (`RING` in its `audio.rs`, 2.9 s at 8 kHz). */
        const val RING = 96

        /**
         * How far the watch's `next` may sit from what has gone out and still be this stream's. The watch is behind by
         * everything it holds (its whole ring, its loader's queue and a credit's worth of frames), so this is not the
         * ring but two of them; a stale u16 from before a restart is thousands of blocks away.
         */
        const val AHEAD = RING * 2

        /** How often the loop looks at the tap and the credits. */
        const val STEP_MS = 8L

        /**
         * Samples read from the tap at a time: 8192 shorts is about 93 ms of 44.1 kHz stereo, far more than one
         * iteration produces, and small enough that the resampler's output always fits `tail`.
         */
        const val CHUNK_SAMPLES = 8_192

        /** Room for a read's worth of resampled samples, in blocks of 22 ms. */
        const val TAIL_BLOCKS = 16

        /**
         * Blocks waiting for the link: 0.7 s. It has to cover a slow patch of the link without throwing a block away,
         * and it must not grow into a second of backlog the watch would then play late: this queue is the only place
         * where the stream can drift away from the song.
         */
        const val MAX_QUEUED = 24
    }
}
