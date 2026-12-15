/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.UnstableApi
import com.metrolist.shared.cast.CastDevice
import java.nio.ByteOrder

/**
 * The watch as one of the phone's outputs.
 *
 * The player's decoded PCM is copied out of Media3's processor chain into a half-second ring ([WatchAudioTap]), and a
 * coroutine turns it into 8 kHz IMA ADPCM blocks and sends them while the watch reports credit. Muting the
 * phone's own sink hides the duplicate: the tap sits before the sink's volume, so the stream keeps its level.
 */
internal object WatchAudioTap {
    private const val TAG = "MetrolistWatch"

    /** Set while the watch is the output: off, the tee costs one flag read per buffer. */
    @Volatile
    var enabled: Boolean = false

    private val lock = Any()
    private var samples = ShortArray(0)
    private var read = 0
    private var size = 0

    @Volatile
    var sampleRate: Int = 0
        private set

    @Volatile
    var channels: Int = 0
        private set

    @Volatile
    var epoch = 0
        private set

    fun flush() =
        synchronized(lock) {
            read = 0
            size = 0
            epoch++
        }

    fun configure(
        rate: Int,
        channelCount: Int,
    ) {
        synchronized(lock) {
            if (rate == sampleRate && channelCount == channels) return
            sampleRate = rate
            channels = channelCount
            // Half a second of the player's PCM. The stream reads it every few ms, so a whole second here was only a
            // second of sound the watch would keep playing after the song was paused - but a quarter second dropped
            // audio whenever the phone stalled for a moment, and a dropped buffer is a hole in the song.
            samples = ShortArray((rate / 2).coerceAtLeast(1) * channelCount)
            read = 0
            size = 0
            epoch++
        }
    }

    fun write(
        source: ShortArray,
        count: Int,
    ) {
        if (!enabled || count <= 0) return
        synchronized(lock) {
            if (!enabled) return
            val capacity = samples.size
            if (capacity == 0) return
            // Only the newest `capacity` samples can matter: the rest is older than the ring itself.
            var at = (count - minOf(count, capacity)).coerceAtLeast(0)
            var n = count - at
            while (n > 0) {
                if (capacity - size <= 0) {
                    // The stream is behind the player: give up the oldest sound in chunks instead of the newest, so
                    // the ring follows the song and can take what just arrived.
                    val drop = minOf(capacity / 4 / channels * channels, size)
                    if (drop <= 0) break
                    read = (read + drop) % capacity
                    size -= drop
                    Log.w(TAG, "watch tap dropped $drop samples: the stream is behind the player")
                }
                val tail = (read + size) % capacity
                val run = minOf(n, capacity - tail, capacity - size)
                if (run <= 0) break
                source.copyInto(samples, tail, at, at + run)
                size += run
                at += run
                n -= run
            }
        }
    }

    /** Copies up to `dest.size` samples out, oldest first; returns how many. */
    fun read(
        dest: ShortArray,
        expectedEpoch: Int = epoch,
    ): Int {
        synchronized(lock) {
            if (epoch != expectedEpoch || size == 0) return 0
            var n = minOf(dest.size, size)
            // Whole frames only: a read that stopped between a left and a right sample would shift every pair after
            // it, and the downmix would average the wrong two channels for the rest of the song.
            val ch = channels.coerceAtLeast(1)
            if (n < size) n -= n % ch
            if (n <= 0) return 0
            var at = 0
            while (at < n) {
                val run = minOf(n - at, samples.size - read)
                samples.copyInto(dest, at, read, read + run)
                at += run
                read = (read + run) % samples.size
            }
            size -= n
            return n
        }
    }

    fun clear() = flush()
}

/** Media3's tee: the player's last PCM stage before the sink, read and passed through untouched. */
@OptIn(UnstableApi::class)
internal class WatchTeeAudioProcessor(
    private val active: () -> Boolean,
) : BaseAudioProcessor() {
    private var scratch = ShortArray(0)

    override fun onConfigure(inputAudioFormat: AudioProcessor.AudioFormat): AudioProcessor.AudioFormat {
        if (inputAudioFormat.encoding != C.ENCODING_PCM_16BIT) return AudioProcessor.AudioFormat.NOT_SET
        return inputAudioFormat
    }

    override fun onFlush(streamMetadata: AudioProcessor.StreamMetadata) {
        if (WatchAudioTap.enabled && active()) WatchAudioTap.flush()
    }

    override fun queueInput(inputBuffer: java.nio.ByteBuffer) {
        val size = inputBuffer.remaining()
        if (size == 0) return
        // A preloaded player can be decoding at the same time. Only the active player owns the tap.
        if (WatchAudioTap.enabled && active()) {
            val count = size / 2
            if (scratch.size < count) scratch = ShortArray(count)
            inputBuffer.order(ByteOrder.nativeOrder()).asShortBuffer().get(scratch, 0, count)
            WatchAudioTap.configure(inputAudioFormat.sampleRate, inputAudioFormat.channelCount)
            WatchAudioTap.write(scratch, count)
        }
        val output = replaceOutputBuffer(size)
        output.put(inputBuffer)
        output.flip()
    }
}

/** One row of the watch's "Play on" page. */
internal data class WatchOutput(
    val id: Int,
    val kind: Int,
    val name: String,
    val colour: Int,
    /** The phone's own device this row means: its speaker, or one headset. Null for a Cast receiver and the watch. */
    val device: AudioDeviceInfo? = null,
) {
    fun toProtocol(): WatchProtocol.Output = WatchProtocol.Output(id, kind, name, colour)
}

/**
 * Where this phone can play: its speaker, its Bluetooth audio devices, the Cast receivers Metrolist discovered, and
 * this watch. Ids are the phone's: they stay stable while the service runs.
 */
internal class WatchOutputs(
    private val context: Context,
) {
    private val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager

    companion object {
        const val ID_PHONE = 0
        const val ID_WATCH = 250
        private const val ID_BLUETOOTH = 1
        private const val ID_CAST = 100

        private val EARPHONE_TYPES =
            setOf(
                AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
                AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
                AudioDeviceInfo.TYPE_BLE_HEADSET,
                AudioDeviceInfo.TYPE_BLE_SPEAKER,
                AudioDeviceInfo.TYPE_BLE_BROADCAST,
                AudioDeviceInfo.TYPE_HEARING_AID,
                AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
                AudioDeviceInfo.TYPE_WIRED_HEADSET,
                AudioDeviceInfo.TYPE_USB_HEADSET,
            )
    }

    /**
     * The list, in the order the watch shows it: the phone, the earphones it has, the Cast receivers it found, and
     * this watch last so its row is always the same one.
     */
    fun list(
        castDevices: List<CastDevice>,
        watching: Boolean,
    ): List<WatchOutput> {
        val rows = ArrayList<WatchOutput>(WatchProtocol.MAX_OUTPUTS)
        val phoneName =
            runCatching {
                android.provider.Settings.Global
                    .getString(context.contentResolver, "device_name")
            }.getOrNull()?.trim()?.takeIf { it.isNotEmpty() } ?: Build.MODEL
        rows += WatchOutput(ID_PHONE, WatchProtocol.OUT_PHONE, phoneName, 0x5AEB, speaker())
        audioDevices().forEachIndexed { index, device ->
            if (rows.size < WatchProtocol.MAX_OUTPUTS - 2) {
                rows +=
                    WatchOutput(
                        ID_BLUETOOTH + index,
                        WatchProtocol.OUT_EARPHONES,
                        deviceName(device),
                        0x2D6A,
                        device,
                    )
            }
        }
        castDevices.take((WatchProtocol.MAX_OUTPUTS - rows.size - 1).coerceAtLeast(0)).forEachIndexed { index, device ->
            rows += WatchOutput(ID_CAST + index, WatchProtocol.OUT_CAST, device.name, 0x5C9F)
        }
        rows += WatchOutput(ID_WATCH, WatchProtocol.OUT_WATCH, "This watch", 0x6C9E)
        return rows.take(WatchProtocol.MAX_OUTPUTS)
    }

    /**
     * The row the AudioTrack really plays on: `deviceId` is the routed device the player reports, so picking the
     * earphones fills the earphones' row instead of falling back to "This phone".
     */
    fun idFor(
        rows: List<WatchOutput>,
        deviceId: Int?,
    ): Int? = rows.firstOrNull { it.kind == WatchProtocol.OUT_EARPHONES && it.device?.id == deviceId }?.id

    /** True when the phone has earphones for the watch to offer. */
    fun hasEarphones(): Boolean = audioDevices().isNotEmpty()

    /**
     * The phone's built-in speaker. Android routes media to a connected headset by itself, so "this phone" has to name
     * the speaker and only the player's own preferred device can move the sound off the headset.
     */
    fun speaker(): AudioDeviceInfo? =
        audio
            .getDevices(AudioManager.GET_DEVICES_OUTPUTS)
            .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }

    private fun audioDevices(): List<AudioDeviceInfo> =
        audio
            .getDevices(AudioManager.GET_DEVICES_OUTPUTS)
            .filter { it.type in EARPHONE_TYPES }
            .sortedBy { it.id }

    /**
     * Moves the phone's own media between its speaker and its Bluetooth headset.
     *
     * Android has no per-app media output: while A2DP is on, everything plays on the headset, and the preferred
     * device is only a hint the platform may ignore. So leaving the speaker means turning the A2DP route off (what
     * every music app does for this), and going back to the headset means turning it on. A wired or LE device is
     * named on the track instead, since no route switch applies to it.
     */
    @Suppress("DEPRECATION")
    fun routeToEarphones(on: Boolean) {
        runCatching { audio.setBluetoothA2dpOn(on) }
        if (!on) {
            // The speaker is what is left once A2DP is off; drop any call-style routing too.
            runCatching { audio.stopBluetoothSco() }
            runCatching { audio.isBluetoothScoOn = false }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                runCatching { audio.clearCommunicationDevice() }
            }
        }
    }

    private fun deviceName(device: AudioDeviceInfo): String {
        // A Bluetooth name needs BLUETOOTH_CONNECT: without it the getter throws, and one row without a name must not
        // cost the watch the whole list.
        val name =
            runCatching {
                device.productName
                    ?.toString()
                    ?.trim()
                    .orEmpty()
            }.getOrNull().orEmpty()
        if (name.isNotEmpty()) return name
        return when (device.type) {
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO -> "Bluetooth"
            AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLE_SPEAKER -> "Bluetooth LE"
            AudioDeviceInfo.TYPE_HEARING_AID -> "Hearing aid"
            else -> "Headphones"
        }
    }
}
