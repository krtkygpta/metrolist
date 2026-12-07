/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.content.Context
import android.os.Build
import android.util.Log
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import java.util.UUID

/**
 * One GATT client on the already bonded watch, next to Nothing X on the same link.
 *
 * It reads the app-channel key K over the shell service, then talks the encrypted firmware channel. There is no
 * second pairing and no bind, so Nothing X keeps working. K lives in memory only and is cleared on close.
 */
@SuppressLint("MissingPermission")
internal class WatchChannel(
    context: Context,
    private val device: BluetoothDevice,
) {
    val events = Channel<ByteArray>(Channel.BUFFERED)

    @Volatile
    var connected = false
        private set

    private val serviceContext = context.applicationContext
    private var gatt: BluetoothGatt? = null

    @Volatile
    private var key: ByteArray? = null

    private var mtu = 23
    private val parser = FirmwareChannel.Parser()
    private val replies = Channel<FirmwareChannel.Packet>(Channel.BUFFERED)
    private val shell = Channel<ByteArray>(Channel.BUFFERED)
    private var op: CompletableDeferred<Int>? = null
    private var connectedOnce: CompletableDeferred<Boolean>? = null
    private val requestLock = Mutex()

    /** The status of each app message the watch took, in the order the frames went out. */
    private val msgStatus = Channel<Int>(Channel.UNLIMITED)

    /**
     * Messages waiting for the wire, in the order their callers submitted them - except a repair, which goes in at
     * the front. A block whose frame never got an answer is one the watch is holding a hole open for: at the front it
     * reaches the watch while that hole is still open and the block plays; at the back it arrives after the blocks
     * behind it, and by then the watch has given the hole up and skipped 30 ms of the song.
     */
    private val pending = ArrayDeque<Outgoing>()

    /** Wakes the writer for [pending]; conflated, because it only has to say that something is there. */
    private val pendingSignal = Channel<Unit>(Channel.CONFLATED)

    /**
     * The frames written and not answered yet, oldest first: the stub answers every `MSG` it took with one status, in
     * that order, so each status belongs to the first frame here. This queue is also the window's count: a frame is in
     * flight for exactly as long as it is in here.
     */
    private val waiters = ArrayDeque<Outgoing>()

    /**
     * Frames in [waiters] whose place was already given back after [FLIGHT_MS]: the stub never answered them, so their
     * status is still owed and is consumed by them when it turns up. They stay in the queue for that reason - a frame
     * dropped from it would make every later status answer the frame in front of its own, and a `FULL` that lands on a
     * block already sent is a block the watch never gets.
     */
    private var forgiven = 0

    /** GATT takes one write at a time. Only the write is serialized: the wait for its answer is not. */
    private val writeLock = Mutex()

    /** The writer and the status demux live as long as the link does. */
    private val linkScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var pumpJob: Job? = null
    private var statusJob: Job? = null

    /** Completes the write-with-response in flight, for a frame too big for a no-response write. */
    @Volatile
    private var writeDone: CompletableDeferred<Int>? = null

    /** One sealed app message and the status the watch will answer it with. */
    private class Outgoing(
        val sealed: ByteArray,
        val done: CompletableDeferred<Int>,
        /** The stream's frames go again when the stub refused one; a request/reply exchange is retried by its caller. */
        val retry: Boolean,
    ) {
        /** When this frame went out: a status that never comes must not hold the window shut for good. */
        var at: Long = 0L

        /** How many refusals it has come back from. */
        var tries: Int = 0

        /** Its place in the window was given back with no answer: its status still has to be eaten when it comes. */
        var forgiven: Boolean = false
    }

    private val callback =
        object : BluetoothGattCallback() {
            override fun onConnectionStateChange(
                g: BluetoothGatt,
                status: Int,
                newState: Int,
            ) {
                if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                    connectedOnce?.complete(true)
                    return
                }
                connectedOnce?.complete(false)
                op?.completeExceptionally(IllegalStateException("Bluetooth disconnected"))
                connected = false
            }

            override fun onServicesDiscovered(
                g: BluetoothGatt,
                status: Int,
            ) {
                op?.complete(status)
            }

            override fun onMtuChanged(
                g: BluetoothGatt,
                value: Int,
                status: Int,
            ) {
                if (status == 0) mtu = value
                op?.complete(status)
            }

            override fun onCharacteristicWrite(
                g: BluetoothGatt,
                c: BluetoothGattCharacteristic,
                status: Int,
            ) {
                op?.complete(status)
                writeDone?.complete(status)
            }

            override fun onDescriptorWrite(
                g: BluetoothGatt,
                d: BluetoothGattDescriptor,
                status: Int,
            ) {
                op?.complete(status)
            }

            override fun onCharacteristicChanged(
                g: BluetoothGatt,
                c: BluetoothGattCharacteristic,
                value: ByteArray,
            ) {
                when (c.uuid) {
                    CMD_N -> {
                        synchronized(parser) { parser.feed(value) }.forEach { packet ->
                            val k = key
                            if (packet.c1 == 0xFFFF && packet.c2 == FirmwareChannel.EVENT && k != null) {
                                val plain = FirmwareChannel.open(k, packet.body)
                                if (plain == null) {
                                    Log.w(TAG, "EVENT that key K cannot open: another host's frame")
                                    return@forEach
                                }
                                val data = FirmwareChannel.appData(plain)
                                if (data == null) {
                                    Log.w(TAG, "EVENT of ${plain.size} B carries no app data")
                                    return@forEach
                                }
                                events.trySend(data)
                            } else if (packet.c1 == 0xFFFF && packet.c2 == (FirmwareChannel.MSG or 0xA000) && k != null) {
                                // The status of an app message. A stream has four frames in flight, so these cannot go
                                // through the one-request-at-a-time path: hand them to whoever asked, in frame order.
                                val plain = FirmwareChannel.open(k, packet.body)
                                if (plain != null && plain.isNotEmpty()) msgStatus.trySend(plain[0].toInt() and 255)
                            } else {
                                replies.trySend(packet)
                            }
                        }
                    }

                    SHELL_N -> shell.trySend(value)
                }
            }

            @Deprecated("Deprecated in Java")
            override fun onCharacteristicChanged(
                g: BluetoothGatt,
                c: BluetoothGattCharacteristic,
            ) {
                @Suppress("DEPRECATION")
                onCharacteristicChanged(g, c, c.value ?: return)
            }
        }

    private suspend fun operation(start: (BluetoothGatt) -> Boolean): Int {
        val g = gatt ?: error("Bluetooth link unavailable")
        val done = CompletableDeferred<Int>()
        op = done
        repeat(50) {
            if (start(g)) return withTimeout(6000) { done.await() }
            delay(20)
        }
        error("Bluetooth operation could not start")
    }

    private fun characteristic(id: UUID) =
        gatt?.services?.firstNotNullOfOrNull { service ->
            service.characteristics.firstOrNull { it.uuid == id }
        }

    /**
     * One write on a characteristic, under the same lock the stream's frames use. The stack runs one GATT operation at
     * a time: a PING written while a block frame was going out made the block's write fail to start, and a block that
     * does not go out is 30 ms of the song the watch never plays. So the two paths take turns instead of racing.
     */
    private suspend fun write(
        id: UUID,
        bytes: ByteArray,
    ) = writeLock.withLock { writeNow(id, bytes) }

    private suspend fun writeNow(
        id: UUID,
        bytes: ByteArray,
    ) {
        val c = characteristic(id) ?: error("Watch GATT service missing")
        val type =
            if (bytes.size <= mtu - 3) {
                BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
            } else {
                BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
            }
        val status =
            operation { g ->
                if (Build.VERSION.SDK_INT >= 33) {
                    g.writeCharacteristic(c, bytes, type) == BluetoothStatusCodes.SUCCESS
                } else {
                    @Suppress("DEPRECATION")
                    c.writeType = type
                    @Suppress("DEPRECATION")
                    c.value = bytes
                    @Suppress("DEPRECATION")
                    g.writeCharacteristic(c)
                }
            }
        if (status != BluetoothGatt.GATT_SUCCESS) error("Watch GATT write failed")
    }

    private suspend fun subscribe(id: UUID) {
        val c = characteristic(id) ?: error("Watch notification characteristic missing")
        val descriptor = c.getDescriptor(CCCD) ?: error("Watch notification descriptor missing")
        gatt?.setCharacteristicNotification(c, true)
        val status =
            operation { g ->
                if (Build.VERSION.SDK_INT >= 33) {
                    g.writeDescriptor(descriptor, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) ==
                        BluetoothStatusCodes.SUCCESS
                } else {
                    @Suppress("DEPRECATION")
                    descriptor.value = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                    @Suppress("DEPRECATION")
                    g.writeDescriptor(descriptor)
                }
            }
        if (status != BluetoothGatt.GATT_SUCCESS) error("Could not subscribe to the watch")
    }

    private suspend fun at(command: String): String {
        while (shell.tryReceive().isSuccess) Unit
        write(SHELL_W, "$command\r\n".toByteArray())
        val out = StringBuilder()
        withTimeout(7000) {
            while (!out.contains("OK") && !out.contains("ERROR")) out.append(String(shell.receive()))
        }
        return out.toString()
    }

    /** Connects and reads K. Throws with a short reason when any step fails. */
    suspend fun open() {
        connectedOnce = CompletableDeferred()
        gatt = device.connectGatt(serviceContext, false, callback, BluetoothDevice.TRANSPORT_LE)
        if (withTimeoutOrNull(15_000) { connectedOnce?.await() } != true) error("Could not connect to the bonded watch")
        runCatching { operation { it.requestMtu(247) } }
        if (operation { it.discoverServices() } != BluetoothGatt.GATT_SUCCESS) error("Watch service discovery failed")
        for (id in listOf(CMD_W, CMD_N, SHELL_W, SHELL_N)) {
            if (characteristic(id) == null) error("Watch channel service not found")
        }
        subscribe(CMD_N)
        subscribe(SHELL_N)
        val reply = at("AT GETSECRET")
        val match = Regex("GETSECRET:([0-9A-Fa-f]{32})").find(reply)
            ?: error("No channel key: the firmware needs the patched stub with K")
        key = ByteArray(16) { match.groupValues[1].substring(it * 2, it * 2 + 2).toInt(16).toByte() }
        connected = true
        statusJob = linkScope.launch { demux() }
        pumpJob = linkScope.launch { pump() }
        if (ping() == null) error("The firmware channel did not answer")
    }

    /** One request/reply exchange; `null` on timeout. */
    private suspend fun request(
        opcode: Int,
        plain: ByteArray,
    ): ByteArray? =
        requestLock.withLock {
            val k = key ?: return null
            write(CMD_W, FirmwareChannel.frame(opcode, plain, k))
            var result: ByteArray? = null
            withTimeoutOrNull(4500) {
                while (result == null) {
                    val packet = replies.receive()
                    if (packet.c1 == 0xFFFF && packet.c2 == (opcode or 0xA000)) {
                        result = FirmwareChannel.open(k, packet.body)
                    }
                }
            }
            result
        }

    /**
     * The connection interval the stream needs: at the default balanced interval a connection event carries a few
     * packets, and the stream wants a block frame every 30 ms plus an answer to each, which is more than that. The
     * watch picks its own interval within what the phone asks for, so this is a request, not a setting.
     */
    fun linkSpeed(fast: Boolean) {
        val g = gatt ?: return
        runCatching {
            g.requestConnectionPriority(
                if (fast) BluetoothGatt.CONNECTION_PRIORITY_HIGH else BluetoothGatt.CONNECTION_PRIORITY_BALANCED,
            )
        }
    }

    /** PING answer: the running slot (`0xFF` = none) and flags. */
    suspend fun ping(): Pair<Int, Int>? {
        val reply = request(FirmwareChannel.PING, byteArrayOf(0)) ?: return null
        if (reply.size != 3 || reply[0].toInt() != 0) return null
        return (reply[1].toInt() and 255) to (reply[2].toInt() and 255)
    }

    /** One generic firmware-channel exchange, used by the bundled app installer. */
    suspend fun call(opcode: Int, payload: ByteArray): ByteArray? = request(opcode, payload)

    /** The negotiated MTU; the installer needs room for a sealed 128-byte DATA frame. */
    fun mtuBytes(): Int = mtu

    /**
     * One message to the running watch app; the firmware status code, or -1 when the link could not take it.
     *
     * Up to [WINDOW] messages may be unanswered at once, so a stream runs at the link's speed instead of one frame per
     * round trip: stop-and-wait carried 0.68x of what the watch plays (`docs/speaker-tuning.md`). A frame the stub
     * refused (FULL, PAUSED) goes again with a backoff; a wait with no answer is the same as a lost frame, and the
     * caller's `seq` decides what that costs. Nothing here throws for a link problem: the caller streams audio and
     * cannot do anything with an exception.
     */
    suspend fun send(data: ByteArray): Int {
        var pause = 20L
        var status = -1
        repeat(ATTEMPTS) { attempt ->
            status = deliver(data)
            if (status >= 0 && status != FirmwareChannel.STATUS_FULL && status != STATUS_PAUSED) return status
            if (attempt < ATTEMPTS - 1) {
                delay(pause)
                pause = (pause * 2).coerceAtMost(400)
            }
        }
        return status
    }

    /**
     * Hands one app message to the link in the order it was submitted, without waiting for the watch: false when the
     * link is gone or the outbox is full. This is what the audio stream uses - the frames must go out in `seq` order,
     * and a wait per frame would pace the stream at one block a round trip.
     */
    fun submit(data: ByteArray): Boolean {
        require(data.size in 1..WatchProtocol.MAX_MESSAGE) { "a watch message is 1..128 bytes" }
        val k = key ?: return false
        if (!connected) return false
        val sealed = FirmwareChannel.frame(FirmwareChannel.MSG, byteArrayOf(0xFF.toByte()) + data, k)
        return enqueue(Outgoing(sealed, CompletableDeferred(), retry = true), front = false)
    }

    /** One frame into [pending] - at the front when it repairs a hole; false when the queue is full. */
    private fun enqueue(
        out: Outgoing,
        front: Boolean,
    ): Boolean {
        synchronized(pending) {
            if (pending.size >= OUTBOX) return false
            if (front) pending.addFirst(out) else pending.addLast(out)
        }
        pendingSignal.trySend(Unit)
        return true
    }

    /** One `MSG` frame on the wire, and the status the stub answered it with. */
    private suspend fun deliver(data: ByteArray): Int {
        require(data.size in 1..WatchProtocol.MAX_MESSAGE) { "a watch message is 1..128 bytes" }
        val k = key ?: return -1
        val sealed = FirmwareChannel.frame(FirmwareChannel.MSG, byteArrayOf(0xFF.toByte()) + data, k)
        val done = CompletableDeferred<Int>()
        if (!enqueue(Outgoing(sealed, done, retry = false), front = false)) return -1
        return withTimeoutOrNull(MSG_REPLY_MS) { done.await() } ?: -1
    }

    /**
     * Writes the queue one frame at a time, in submission order - a repair first - and never waits for the answer:
     * that is why the frames cannot overtake each other. The window is what stops a fifth from arriving at a stub
     * that drops it.
     *
     * A frame whose write does not start is written again, never given up: the stack refuses a write while another GATT
     * operation is in flight (a PING, a reply), and dropping the frame there cost the song one block - which is what
     * the stutter was, one hole every time a PING went out.
     */
    private suspend fun pump() {
        while (true) {
            val out = nextPending() ?: break
            while (true) {
                while (!takeFlight()) delay(2)
                if (writeFrame(out.sealed, out)) break
                // `writeFrame` took its place back out of `waiters` when the write did not start, so nothing else is
                // owed here. A link that is gone ends the frame; a busy one gets another try in a moment.
                if (!connected) {
                    out.done.complete(-1)
                    break
                }
                delay(WRITE_BACKOFF_MS)
            }
        }
    }

    /** The frame to write next, repairs first; null once the link is gone. */
    private suspend fun nextPending(): Outgoing? {
        while (connected) {
            synchronized(pending) { pending.removeFirstOrNull() }?.let { return it }
            // Ends with the pump job: `close` sets `connected` and cancels it.
            pendingSignal.receive()
        }
        return null
    }

    /** One of the [WINDOW] places, or false while they are all taken. */
    private fun takeFlight(): Boolean {
        synchronized(waiters) {
            val live = waiters.size - forgiven
            if (live < WINDOW) return true
            // The stub drops a frame whose inbox was busy without answering it, and that frame would hold its place
            // for good. Give back that one frame after [FLIGHT_MS] with no answer - not the whole window: the other
            // three carry blocks that are still on their way to the watch. The frame stays in `waiters`, because its
            // status is still owed and must not be handed to the frame behind it.
            val oldest = waiters.firstOrNull()
            if (oldest == null) {
                forgiven = 0
                return true
            }
            if (oldest.forgiven || System.nanoTime() - oldest.at < FLIGHT_NS || forgiven >= WINDOW) return false
            oldest.forgiven = true
            forgiven++
            // A block whose status never came is sent once more, as a new frame: the watch's ring keeps a block under
            // its `seq` and ignores the copy, so a resend costs one frame and can repair the 30 ms hole it would
            // otherwise leave. Bounded, or a link that answers nothing would double the traffic for ever.
            if (oldest.retry && oldest.tries < REFUSALS) {
                val again = Outgoing(oldest.sealed, CompletableDeferred(), retry = true)
                again.tries = oldest.tries + 1
                // Ahead of the blocks that went out after it: the hole the watch holds is this frame's, and it is the
                // next block that plays, not the newest one.
                if (enqueue(again, front = true)) Log.w(TAG, "no answer for ${FLIGHT_MS}ms: frame sent again first")
            }
        }
        Log.w(TAG, "no answer for ${FLIGHT_MS}ms: one frame given back")
        return true
    }

    /** Gives each status to the oldest unanswered frame, which is the one the stub answered. */
    private suspend fun demux() {
        for (status in msgStatus) {
            val out =
                synchronized(waiters) {
                    val first = waiters.removeFirstOrNull()
                    if (first != null && first.forgiven) {
                        // A frame whose place was given back: the status is still the stub's answer to it, and it is
                        // eaten here so the next status answers the next frame.
                        first.forgiven = false
                        forgiven = (forgiven - 1).coerceAtLeast(0)
                    }
                    first
                } ?: continue
            if (out.done.isCompleted) continue
            out.done.complete(status)
            // FULL and PAUSED are answers the stub gives without taking the message: the frame goes again, behind
            // the ones already waiting. The watch's ring keeps the block when it still has room for it.
            if (out.retry &&
                (status == FirmwareChannel.STATUS_FULL || status == STATUS_PAUSED) &&
                out.tries < REFUSALS
            ) {
                out.tries++
                // Its block is the one the ring is waiting for: it goes before the frames that came after it.
                if (enqueue(out, front = true)) Log.w(TAG, "frame refused by the watch: sent again first")
            }
        }
    }

    /**
     * One sealed frame on the command characteristic, returning as soon as the stack has it when that needs no
     * response - the app's own reply is the real acknowledgement - so four frames can be away at once.
     */
    private suspend fun writeFrame(
        bytes: ByteArray,
        out: Outgoing,
    ): Boolean =
        writeLock.withLock {
            val g = gatt ?: return@withLock false
            val c = characteristic(CMD_W) ?: return@withLock false
            val type =
                if (bytes.size <= mtu - 3) {
                    BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
                } else {
                    BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
                }
            val done = CompletableDeferred<Int>()
            val acked = type == BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
            writeDone = if (acked) done else null
            // Registered under the write lock, so the queue order is the order the frames go on the wire.
            out.at = System.nanoTime()
            synchronized(waiters) { waiters.addLast(out) }
            val started =
                runCatching {
                    if (Build.VERSION.SDK_INT >= 33) {
                        g.writeCharacteristic(c, bytes, type) == BluetoothStatusCodes.SUCCESS
                    } else {
                        @Suppress("DEPRECATION")
                        c.writeType = type
                        @Suppress("DEPRECATION")
                        c.value = bytes
                        @Suppress("DEPRECATION")
                        g.writeCharacteristic(c)
                    }
                }.getOrDefault(false)
            if (!started) {
                synchronized(waiters) { waiters.remove(out) }
                writeDone = null
                return@withLock false
            }
            if (!acked) return@withLock true
            val status = withTimeoutOrNull(6000) { done.await() }
            writeDone = null
            status == BluetoothGatt.GATT_SUCCESS
        }

    fun close() {
        connected = false
        key?.fill(0)
        key = null
        pumpJob?.cancel()
        pumpJob = null
        statusJob?.cancel()
        statusJob = null
        linkScope.cancel()
        // Nobody is waiting for these any more: a caller that still is gets -1 instead of its timeout.
        synchronized(waiters) {
            while (true) (waiters.removeFirstOrNull() ?: break).done.complete(-1)
            forgiven = 0
        }
        synchronized(pending) { pending.clear() }
        msgStatus.close()
        gatt?.let {
            runCatching { it.disconnect() }
            runCatching { it.close() }
        }
        gatt = null
        events.close()
        replies.close()
        shell.close()
    }

    companion object {
        const val STATUS_PAUSED = 9

        /** App messages in flight: the stub keeps four unanswered and drops a fifth. */
        private const val WINDOW = 4

        /** Messages the caller may have handed over and the link has not written yet. */
        private const val OUTBOX = 16

        /**
         * How long a frame may go unanswered before that frame is given back to the window: about six connection
         * intervals. The watch holds a hole open for as long as its loader still has sound, about a third of a second,
         * and the repair only starts when the wait is over - so the wait has to leave room for the frame to go out, or
         * the hole is given up before the block that fills it is even sent.
         */
        private const val FLIGHT_MS = 200L

        private const val FLIGHT_NS = FLIGHT_MS * 1_000_000

        /** Times a frame the stub refused goes again before it is given up on. */
        private const val REFUSALS = 2

        /** How long a frame whose write the stack would not start waits before it is written again. */
        private const val WRITE_BACKOFF_MS = 4L

        /** How long one message's status may take before the frame counts as lost: the watch answers in an interval. */
        private const val MSG_REPLY_MS = 600L

        /** Tries at one frame before it is given up on. */
        private const val ATTEMPTS = 4

        private const val TAG = "MetrolistWatch"

        private val CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
        private val CMD_W = UUID.fromString("0000fff2-0000-1000-8000-00805f9b34fb")
        private val CMD_N = UUID.fromString("0000fff1-0000-1000-8000-00805f9b34fb")
        private val SHELL_W = UUID.fromString("77d4ff01-2fe2-2334-0d35-9ccd078f529c")
        private val SHELL_N = UUID.fromString("77d4ff02-2fe2-2334-0d35-9ccd078f529c")
    }
}
