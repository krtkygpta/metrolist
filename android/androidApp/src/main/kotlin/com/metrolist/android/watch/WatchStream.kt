/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import android.util.Log
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlin.coroutines.coroutineContext
import kotlin.math.roundToInt

/**
 * Streams the player's PCM as 8 kHz IMA ADPCM through the watch app channel.
 * Capture and Bluetooth delivery run separately: waiting for a transport acknowledgement must not stop the
 * PCM tap from being drained. Both the encoded queue and the watch's playback ring are bounded.
 * Sequence numbers describe source blocks, including blocks dropped when the queue fills. A retry keeps its
 * number so the watch can discard duplicates and conceal short gaps without changing playback duration.
 */
internal class WatchStream(
    /** Writes one frame to the link and waits for its status, as Watch Menu 2's host does; false on a dead link. */
    private val send: suspend (ByteArray) -> Boolean,
    /** The stream ended without being asked to (a dead link): the service reconnects. */
    private val onStopped: () -> Unit = {},
    private val onMissingSource: suspend () -> Unit = {},
    private val onBuffering: (Boolean) -> Unit = {},
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var job: Job? = null

    /** Which run of the loop this is: a job that ends late must not tidy up the run that replaced it. */
    @Volatile
    private var generation = 0

    private data class Block(
        val epoch: Int,
        val sequence: Int,
        val bytes: ByteArray,
    )

    /**
     * 0..=1, from the watch's crown. The watch applies it to its own samples (squared, so its steps sound even);
     * scaling here as well would square the level twice and make the last half of the crown's travel nearly silent.
     */
    @Volatile
    var volume: Float = 1f

    /** Successfully acknowledged blocks in this run, for the end-of-stream diagnostic. */
    @Volatile
    private var sent = 0

    @Volatile
    private var caughtUp = false

    // New thumbnail rows only go out after priming, when the sender had no backlog.
    fun artworkWindow(): Boolean = buffered() && caughtUp

    // The watch primes its speaker after 18 acknowledged 29.75 ms blocks.
    fun buffered(): Boolean = running && sent >= 18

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
     * The phone wants its sound on the watch's speaker: open it (`M1o`) and start at block 0. The service calls this
     * when the user picks the watch, and again when a paused song starts playing on it.
     */
    @Synchronized
    fun open() {
        stop()
        sent = 0
        start()
    }

    private fun start() {
        generation++
        val mine = generation
        // Arm before the route changes. The previous producer reads only its own epoch.
        WatchAudioTap.enabled = true
        running = true
        caughtUp = false
        onBuffering(true)
        idle = false
        val previous = job
        previous?.cancel()
        job =
            scope.launch {
                try {
                    previous?.cancelAndJoin()
                    if (mine != generation) return@launch
                    run()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    // The link went away under the stream. That is not worth the app: the service reconnects and the
                    // watch asks for its speaker again.
                    Log.w(TAG, "watch stream stopped", error)
                } finally {
                    synchronized(this@WatchStream) {
                        if (mine == generation) {
                            WatchAudioTap.enabled = false
                            WatchAudioTap.clear()
                            running = false
                            onBuffering(false)
                            Log.w(TAG, "watch stream ended on its own after $sent blocks")
                            onStopped()
                        }
                    }
                }
            }
    }

    private suspend fun run() =
        coroutineScope {
            val queue = Channel<Block>(MAX_QUEUED)
            var opened = -1
            val producer = launch { capture(queue) }
            try {
                openSpeaker()
                var pending: Block? = null
                while (isActive) {
                    idle = true
                    val block =
                        pending ?: kotlinx.coroutines.withTimeoutOrNull(4_000L) { queue.receive() }
                            ?: error("No decoded audio for four seconds")
                    pending = null
                    idle = false
                    if (block.epoch != WatchAudioTap.epoch) continue
                    // The first decoder format change is not a seek. Reopening here
                    // would close the speaker we just started, before its first sample.
                    if (opened == -1) opened = block.epoch
                    if (opened != block.epoch) {
                        // Opening resets both the speaker queue and sequence counter after a seek.
                        caughtUp = false
                        sent = 0
                        onBuffering(true)
                        openSpeaker()
                        opened = block.epoch
                    }
                    if (block.bytes.isEmpty() || block.epoch != WatchAudioTap.epoch) continue
                    // Only overlap acknowledgements when behind. The channel enqueues synchronously
                    // before suspending, so both writes start in sequence, even on different dispatchers.
                    val next = queue.tryReceive().getOrNull()
                    val primed = buffered()
                    caughtUp = next == null
                    if (next != null && next.epoch == opened && next.bytes.isNotEmpty()) {
                        val first = async(start = CoroutineStart.UNDISPATCHED) { transmit(block) }
                        val second = async(start = CoroutineStart.UNDISPATCHED) { transmit(next) }
                        if (first.await()) sent++
                        if (second.await()) sent++
                    } else {
                        pending = next
                        if (transmit(block)) sent++
                    }
                    if (!primed && buffered()) onBuffering(false)
                }
            } finally {
                producer.cancel()
                queue.cancel()
            }
        }

    private suspend fun transmit(block: Block): Boolean {
        if (block.epoch != WatchAudioTap.epoch) return false
        val frame = WatchProtocol.audioBlock(block.sequence, block.bytes)
        if (send(frame)) return true
        delay(RETRY_MS)
        if (block.epoch != WatchAudioTap.epoch) return false
        if (!send(frame)) {
            if (block.epoch != WatchAudioTap.epoch) return false
            error("watch audio link stalled")
        }
        return true
    }

    private suspend fun openSpeaker() {
        check(send(WatchProtocol.audioOpen(WatchAudioCodec.LINK_KHZ, upsample = false)))
        check(send(WatchProtocol.audioVolume((volume * 100).roundToInt())))
    }

    private suspend fun capture(queue: Channel<Block>) {
        var codec = WatchAudioCodec.Encoder()
        var downmixer: WatchDownmixer? = null
        // Retry only once per handoff, and only if the player never delivered PCM.
        // A congested BLE writer must never trigger a seek.
        val startedAt = System.nanoTime()
        var waitingForSource = true
        var epoch = -1
        var channels = 0
        val pcm = ShortArray(CHUNK_SAMPLES)
        val mono = ShortArray(CHUNK_SAMPLES)
        val tail = ShortArray(WatchAudioCodec.BLOCK_SAMPLES)
        var tailCount = 0
        var sequence = 0
        while (coroutineContext.isActive) {
            val current = WatchAudioTap.epoch
            val tapRate = WatchAudioTap.sampleRate
            val tapChannels = WatchAudioTap.channels
            if (tapRate > 0 && tapChannels > 0 && current != epoch) {
                // Wake an idle sender even when the seek is still buffering.
                if (epoch != -1) queue.send(Block(current, 0, ByteArray(0)))
                epoch = current
                sequence = 0
                channels = tapChannels
                downmixer = WatchDownmixer(tapRate)
                codec = WatchAudioCodec.Encoder()
                tailCount = 0
            }
            val mixer = downmixer
            if (mixer != null && channels > 0) {
                val n = WatchAudioTap.read(pcm, epoch)
                if (n > 0) {
                    waitingForSource = false
                    val produced = mixer.process(pcm, n / channels, channels, mono)
                    for (i in 0 until produced) {
                        tail[tailCount++] = mono[i]
                        if (tailCount < tail.size) continue
                        val block = WatchAudioCodec.block(codec, tail, tailCount)
                        tailCount = 0
                        if (!queue.trySend(Block(epoch, sequence, block)).isSuccess) {
                            Log.w(TAG, "watch audio queue full; dropping source block $sequence")
                        }
                        sequence = (sequence + 1) and 0xffff
                    }
                }
            }
            if (waitingForSource && System.nanoTime() - startedAt >= 900_000_000L) {
                waitingForSource = false
                onMissingSource()
            }
            delay(STEP_MS)
        }
    }

    // Drain pending writes before the stop command, including a cancelled seek.
    suspend fun stopAndJoin() {
        val previous =
            synchronized(this) {
                val active = job
                stop()
                active
            }
        previous?.join()
    }

    @Synchronized
    fun stop() {
        // The job in flight is no longer this run: its cleanup must not reach the one that follows.
        generation++
        job?.cancel()
        running = false
        onBuffering(false)
        idle = false
        WatchAudioTap.enabled = false
        WatchAudioTap.clear()
    }

    private companion object {
        const val TAG = "MetrolistWatch"

        /** How often the loop looks at the tap and the link. */
        const val STEP_MS = 8L

        /** How long the loop waits before it tries a block the link could not take again. */
        const val RETRY_MS = 20L

        const val CHUNK_SAMPLES = 8_192

        /**
         * At most 5.5 seconds of encoded source audio. Longer link stalls drop new blocks; their sequence gaps
         * remain visible to the watch. Keeping capture separate protects the much smaller PCM tap from send delays.
         */
        const val MAX_QUEUED = 184
    }
}
