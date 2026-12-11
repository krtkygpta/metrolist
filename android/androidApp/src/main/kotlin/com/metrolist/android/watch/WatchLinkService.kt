/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioDeviceInfo
import android.os.Build
import android.os.IBinder
import android.os.SystemClock
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import coil3.ImageLoader
import com.metrolist.android.MainActivity
import com.metrolist.android.deviceconnect.AndroidDeviceConnect
import com.metrolist.android.playback.PlayerConnection
import com.metrolist.android.watch.WatchNodeBook.Entry
import com.metrolist.android.watch.WatchNodeBook.Kind
import com.metrolist.shared.db.MusicDatabase
import com.metrolist.shared.model.SongItem
import com.metrolist.shared.settings.Settings
import com.metrolist.shared.state.GlobalYouTubeRepository
import com.metrolist.shared.state.SongLibraryState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.koin.mp.KoinPlatform
import kotlin.math.roundToInt

/**
 * Holds the watch link while Settings → Watch is on, but only while it is needed.
 *
 * The phone stays the only YouTube Music client: the watch names a node and an item and this service answers with
 * names, colours and play state, and applies transport, like and volume commands to the app's own player.
 *
 * A connected-device foreground service keeps the GATT link alive while the app is backgrounded. A link that stays
 * up all the time keeps the watch's radio answering connection events all day and costs both batteries, so the link
 * is held only while something uses it: songs are playing, the user is in Metrolist itself, or they picked the watch
 * as the output. Otherwise it is dropped and the next start brings it back - the watch asks for it again with a
 * hello, so a link dropped between two watch frames costs a reconnect and nothing else.
 */
class WatchLinkService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private lateinit var player: PlayerConnection
    private lateinit var database: MusicDatabase
    private lateinit var imageLoader: ImageLoader

    private val book = WatchNodeBook()
    private var content: WatchContent? = null
    private var kinds: Map<Int, Kind> = emptyMap()
    private var connectJob: Job? = null
    private var linkJob: Job? = null
    private var installJob: Job? = null
    private var searchJob: Job? = null
    private var installRequest: WatchInstallTarget? = null

    /** Where this phone can play, for the watch's "Play on" page. */
    private val outputs by lazy { WatchOutputs(this) }

    /** The phone's player into the watch's speaker, while the watch is the output. */
    private val stream by lazy {
        WatchStream(
            send = { frame -> channel?.send(frame).let { it != null && it >= 0 } },
            onStopped = ::streamStopped,
        )
    }

    /** The stream ended without being asked to (a dead link): the phone's own sink was muted for it, so undo that. */
    private fun streamStopped() {
        val restore = mutedVolume ?: return
        mutedVolume = null
        scope.launch {
            withContext(Dispatchers.Main.immediate) { player.setVolumeFromRemote(restore) }
        }
    }

    /** The local volume the stream muted, put back when the watch stops being the output. */
    private var mutedVolume: Float? = null

    /**
     * The user picked the watch as the output. Kept apart from [WatchStream.running], which is false while the song is
     * paused: the picker must still fill the watch's row then.
     */
    @Volatile
    private var watchSelected = false

    /** The last now-playing frame, and when: a repeat of it is not worth a frame while the stream runs. */
    private var lastNow: WatchProtocol.NowPlaying? = null

    private var lastNowAt = 0L

    /** Metrolist itself is on screen: the watch link is held for it. */
    @Volatile
    private var onScreen = false

    /** Test connection (or an install) keeps the link up until this time, even with nothing playing. */
    @Volatile
    private var forcedUntil = 0L

    /** The connected-device notification is up; `startForeground` is only needed once per foreground spell. */
    @Volatile
    private var inForeground = false

    @Volatile
    private var channel: WatchChannel? = null

    @Volatile
    private var deviceName: String? = null

    /** The playing track's average artwork colour, RGB565, for the watch's player background. */
    @Volatile
    private var nowColour: Int = 0

    /** Koin is up and the player is available; a service restart before that cannot serve the link. */
    private var ready = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val koin = runCatching { KoinPlatform.getKoin() }.getOrNull()
        if (koin == null) {
            stopSelf()
            return
        }
        player = koin.get()
        database = koin.get()
        imageLoader = koin.get()
        content =
            WatchContent(
                context = this,
                database = database,
                repository = GlobalYouTubeRepository.instance,
                colours = ArtworkColours(this, imageLoader),
            )
        createNotificationChannel()
        ready = true
    }

    override fun onStartCommand(
        intent: Intent?,
        flags: Int,
        startId: Int,
    ): Int {
        if (!ready) {
            // A started service must still enter the foreground once before it stops.
            runCatching { startInForeground() }
            stopSelf()
            return START_NOT_STICKY
        }
        when (intent?.action) {
            ACTION_STOP -> {
                stopLink()
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_RECONNECT -> reconnect()
            ACTION_INSTALL -> requestInstall(WatchInstallTarget.APP)
            ACTION_INSTALL_LOADER -> requestInstall(WatchInstallTarget.LOADER)
            ACTION_VISIBLE -> {
                onScreen = intent.getBooleanExtra(EXTRA_VISIBLE, true)
                start()
                // Nothing needs the link any more (a short visit with nothing playing): the loop parks it.
                return START_STICKY
            }
            else -> start()
        }
        return START_STICKY
    }

    private fun start() {
        if (!WatchSettings.enabled(this)) {
            stopSelf()
            return
        }
        // A started service must enter the foreground once, even when the link is parked right after.
        startInForeground()
        if (linkJob == null) linkJob = scope.launch { followLink() }
    }

    /**
     * Holds the link only while [linkWanted] is true: the switch is on and there is something to serve (playing
     * songs, the app on screen, the watch as the output, a recent watch session, an install or a test). Between two
     * uses it drops the link and leaves the foreground; the loop stays to bring it back.
     */
    private suspend fun followLink() {
        while (currentCoroutineContext().isActive) {
            if (linkWanted()) {
                if (connectJob?.isActive != true) connectJob = scope.launch { runLink() }
                // Wakes at once when playback stops; the timeout covers the slower reasons (the app leaving the
                // screen, the watch going quiet, the test running out), which the next check notices.
                withTimeoutOrNull(LINK_POLL_MS) { player.isPlaying.first { !it } }
                continue
            }
            connectJob?.cancel()
            connectJob = null
            park()
            withTimeoutOrNull(LINK_POLL_MS) { player.isPlaying.first { it } }
        }
    }

    private fun linkWanted(): Boolean {
        if (!WatchSettings.enabled(this)) return false
        if (player.isPlaying.value || onScreen || watchSelected) return true
        // The user asked for the link itself: an install, or Test connection.
        if (installRequest != null || installJob?.isActive == true) return true
        if (SystemClock.elapsedRealtime() < forcedUntil) return true
        // A watch app that is being used: its frames keep coming while the user browses, so a pause does not cut
        // the session off under them.
        return System.currentTimeMillis() - WatchLinkState.status.value.lastFrameAt < WATCH_IDLE_MS
    }

    /** Nothing needs the link: drop it and leave the foreground, keeping the switch on for the next start. */
    private fun park() {
        installJob?.cancel()
        installJob = null
        channel?.let { runCatching { it.close() } }
        channel = null
        book.clear()
        WatchLinkState.update { WatchLinkStatus(enabled = true, phase = WatchLinkPhase.STANDBY) }
        inForeground = false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    private fun reconnect() {
        connectJob?.cancel()
        connectJob = null
        installJob?.cancel()
        installJob = null
        installRequest = null
        channel?.let { runCatching { it.close() } }
        channel = null
        forcedUntil = SystemClock.elapsedRealtime() + TEST_HOLD_MS
        start()
    }

    private fun stopLink() {
        connectJob?.cancel()
        connectJob = null
        installJob?.cancel()
        installJob = null
        searchJob?.cancel()
        searchJob = null
        installRequest = null
        channel?.let { runCatching { it.close() } }
        channel = null
        book.clear()
        WatchLinkState.reset()
        inForeground = false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    override fun onDestroy() {
        runCatching { stream.stop() }
        stopLink()
        scope.cancel()
        super.onDestroy()
    }

    // ---- the link ----

    private suspend fun runLink() {
        var backoff = 1_000L
        while (currentCoroutineContext().isActive) {
            val device = bondedWatch()
            if (device == null) {
                if (WatchLinkState.status.value.phase != WatchLinkPhase.NO_PERMISSION) {
                    setPhase(WatchLinkPhase.ERROR, detail = "No bonded watch. Pair it once in Nothing X.")
                }
                delay(15_000)
                continue
            }
            deviceName = runCatching { device.name }.getOrNull()
            setPhase(WatchLinkPhase.CONNECTING)
            var link: WatchChannel? = null
            try {
                link = WatchChannel(this, device)
                link.open()
                channel = link
                WatchSettings.setAddress(this, device.address)
                setPhase(WatchLinkPhase.CONNECTED)
                buildContent()
                backoff = 1_000L
                coroutineScope {
                    launch { publishState(link) }
                    launch { followPlayback() }
                    launch { ticker(link) }
                    launch { pollEvents(link) }
                    installRequest?.let { target ->
                        installRequest = null
                        installJob = launch { runInstall(link, target) }
                    }
                    for (frame in link.events) {
                        handle(link, frame)
                    }
                }
                setPhase(WatchLinkPhase.WAITING_FOR_WATCH)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                setPhase(WatchLinkPhase.ERROR, detail = error.message)
            } finally {
                installJob?.cancel()
                installJob = null
                installRequest = null
                channel = null
                runCatching { link?.close() }
            }
            delay(backoff)
            backoff = (backoff * 2).coerceAtMost(60_000L)
        }
    }

    private suspend fun buildContent() {
        val content = content ?: return
        val built =
            runCatching { content.build() }
                .onFailure { Log.w(TAG, "watch content build failed", it) }
                .getOrNull() ?: return
        kinds = built.kinds
        book.replace(built.root, built.nodes)
        Log.i(
            TAG,
            "watch content built: ${built.nodes.size} nodes, ${built.kinds.size} kinds, " +
                "${built.root.entries.size} root categories",
        )
    }

    private fun requestInstall(target: WatchInstallTarget) {
        if (installJob?.isActive == true) {
            Log.i(TAG, "install already running")
            return
        }
        val current = channel
        if (current != null && current.connected) {
            installJob = scope.launch { runInstall(current, target) }
        } else {
            installRequest = target
            start()
        }
    }

    private suspend fun publishState(link: WatchChannel) {
        combine(
            player.currentSong,
            player.isPlaying,
            player.currentPosition,
            player.duration,
            player.volume,
        ) { song, playing, position, duration, volume ->
            // Reading the artwork may fail or be slow: it must never take the link down with it.
            val colour = song?.let { s -> runCatching { content?.colourOf(s) }.getOrNull() } ?: 0
            nowColour = colour
            nowPlaying(song, playing, position, duration, volume, colour)
        }.distinctUntilChanged()
            .collect { sendNow(link, it) }
    }

    private suspend fun ticker(link: WatchChannel) {
        while (currentCoroutineContext().isActive) {
            delay(10_000)
            runCatching { link.send(WatchProtocol.heartbeat()) }
        }
    }

    /**
     * The stub emits an EVENT only after the host sends a frame. Poll PING at the reference host's cadence so
     * watch taps do not wait for the 10-second heartbeat.
     */
    private suspend fun pollEvents(link: WatchChannel) {
        while (currentCoroutineContext().isActive) {
            delay(250)
            // While audio flows the block frames themselves flush the watch's own frames (the stub drains after every
            // host frame, and the loader kicks it as soon as the app sends), so this poll is only for an idle link.
            // A PING during the stream is worse than useless: it is a frame on the same characteristic, and a block
            // whose write it got in the way of is 30 ms of the song the watch never plays. The one exception is a
            // stream with nothing to hand over: the watch's own frames (a stop, the crown) can only arrive on a frame
            // from here, so without this PING they would wait for the next block.
            if (stream.running && !stream.idle()) continue
            runCatching { link.ping() }
                .onFailure { Log.w(TAG, "watch event poll failed", it) }
        }
    }

    private suspend fun handle(
        link: WatchChannel,
        frame: ByteArray,
    ) {
        val command = WatchProtocol.parse(frame)
        if (command == null) {
            Log.w(TAG, "dropped watch frame (${frame.size} B): " + frame.joinToString("") { "%02X".format(it) })
            return
        }
        Log.i(TAG, "watch command: $command")
        try {
            WatchLinkState.update { it.copy(lastFrameAt = System.currentTimeMillis()) }
            when (command) {
                WatchProtocol.Command.Hello -> {
                    sendNow(link, snapshot())
                    sendCategories(link)
                    // A watch app that just started has no speaker open, so a song the watch is supposed to play would
                    // stay silent until someone picked the output again. The hello says the app is there and listening.
                    if (watchSelected && player.isPlaying.value && !stream.running) startWatchStream()
                    // The stream is left alone: a hello also goes out after a missed heartbeat while the watch is
                    // still playing, and restarting the blocks there would number them from 0 against a watch whose
                    // ring is far ahead - every block dropped until the two caught up. A fresh watch app opens its
                    // own speaker and says `R`, which is what restarts the stream.
                }

                is WatchProtocol.Command.Browse -> {
                    if (command.node == WatchProtocol.ROOT_NODE) sendCategories(link) else sendList(link, command.node)
                }

                is WatchProtocol.Command.Play -> play(link, command.node, command.index)

                is WatchProtocol.Command.Transport -> {
                    // The player lives on the main thread and rejects calls from this background coroutine.
                    withContext(Dispatchers.Main.immediate) {
                        when (command.command) {
                            WatchProtocol.CMD_TOGGLE -> player.setPlayingFromRemote(!player.isPlaying.value)
                            WatchProtocol.CMD_NEXT -> player.skipToNextFromRemote()
                            WatchProtocol.CMD_PREV -> player.skipToPreviousFromRemote()
                        }
                    }
                }

                is WatchProtocol.Command.Like -> setLiked(command.on)

                is WatchProtocol.Command.Volume ->
                    withContext(Dispatchers.Main.immediate) {
                        player.setVolumeFromRemote((command.level / 100f).coerceIn(0f, 1f))
                    }

                WatchProtocol.Command.Queue -> sendQueue(link)

                is WatchProtocol.Command.QueuePlay -> playQueue(link, command.index)

                is WatchProtocol.Command.Search -> search(link, command.query)

                WatchProtocol.Command.Outputs -> sendOutputs(link)

                is WatchProtocol.Command.SelectOutput -> selectOutput(link, command.id)

                WatchProtocol.Command.Ready -> stream.ready()

                is WatchProtocol.Command.WatchVolume -> stream.volume = command.level / 100f

                WatchProtocol.Command.StreamLeave -> {
                    watchSelected = false
                    stopWatchStream()
                }
            }
            // Authoritative state after every command: the watch never keeps an optimistic value.
            if (command !is WatchProtocol.Command.Hello &&
                command !is WatchProtocol.Command.Browse &&
                command !is WatchProtocol.Command.Queue &&
                command !is WatchProtocol.Command.Search &&
                command !is WatchProtocol.Command.Outputs &&
                command !is WatchProtocol.Command.Ready &&
                command !is WatchProtocol.Command.WatchVolume &&
                command !is WatchProtocol.Command.StreamLeave
            ) {
                sendNow(link, snapshot())
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            Log.w(TAG, "watch command failed: $command", error)
        }
    }

    // ---- answers ----

    private fun snapshot(): WatchProtocol.NowPlaying =
        nowPlaying(
            song = player.currentSong.value,
            playing = player.isPlaying.value,
            position = player.currentPosition.value,
            duration = player.duration.value,
            volume = player.volume.value,
            colour = nowColour,
        )

    private fun nowPlaying(
        song: SongItem?,
        playing: Boolean,
        position: Long,
        duration: Long,
        volume: Float,
        colour: Int,
    ): WatchProtocol.NowPlaying =
        WatchProtocol.NowPlaying(
            playing = playing,
            liked = song != null && SongLibraryState.isInLibrary(song),
            hasTrack = song != null,
            positionPercent = if (duration > 0L) ((position * 100L) / duration).toInt().coerceIn(0, 100) else 0,
            // While the watch plays the stream, the phone's own sink is muted and the level the user sees on the watch
            // is the stream's, set by the watch's crown.
            volumePercent = (if (stream.running) stream.volume else volume).times(100f).roundToInt().coerceIn(0, 100),
            title = song?.let { it.customTitle ?: it.title }.orEmpty(),
            artist = song?.artists?.joinToString(", ") { it.name }.orEmpty(),
            colour = colour,
        )

    private suspend fun sendNow(
        link: WatchChannel,
        now: WatchProtocol.NowPlaying,
    ) {
        val at = System.currentTimeMillis()
        val last = lastNow
        // While the watch plays the stream, every frame races a block for the link's one write slot, and each one
        // waits for a round trip: the progress bar can wait, the sound cannot. A new track or play state still goes
        // out at once, so the title never lags behind the song.
        if (stream.running &&
            last != null &&
            at - lastNowAt < NOW_MS &&
            last.copy(positionPercent = now.positionPercent) == now
        ) {
            return
        }
        lastNow = now
        lastNowAt = at
        send(link, WatchProtocol.nowPlaying(now), "now playing")
    }

    /** One frame to the watch; a failure is logged, never thrown at the link loop. */
    private suspend fun send(
        link: WatchChannel,
        frame: ByteArray,
        what: String,
    ) {
        runCatching { link.send(frame) }
            .onFailure { Log.w(TAG, "sending $what failed (${frame.size} B)", it) }
    }

    /**
     * The watch's "Play on" page: what this phone can play on, and which one it uses now. `reopen` makes a phone that
     * still has the watch as its output open its speaker again: the watch asks for this page when its speaker closed
     * under it (a call, an alarm) or never opened, and the row it gets back cannot make sound by itself.
     */
    private suspend fun sendOutputs(
        link: WatchChannel,
        reopen: Boolean = true,
    ) {
        // Cast discovery puts mDNS and DLNA on the local network, which Android asks the user about (a plain watch
        // tap must never raise that). Look around only when the app may already use the local network; a receiver
        // found later shows up on the next answer, not on this one.
        if (Settings.shared.castEnabled && AndroidDeviceConnect.canUseLocalNetwork(this)) {
            runCatching { player.startCastDiscovery() }
        }
        val rows = outputs.list(player.castDevices.value, stream.running)
        send(link, WatchProtocol.outputs(selectedOutput(rows), rows.map { it.toProtocol() }), "outputs")
        if (reopen && watchSelected && player.isPlaying.value) reopenWatchStream()
    }

    private fun selectedOutput(rows: List<WatchOutput>): Int? {
        if (watchSelected) return WatchOutputs.ID_WATCH
        val cast = player.castState.value
        if (cast.isConnected) {
            val name = cast.device?.name
            rows.firstOrNull { it.kind == WatchProtocol.OUT_CAST && it.name == name }?.let { return it.id }
            return null
        }
        // The earphones the AudioTrack really plays on: the filled row is the truth, never "This phone" by default.
        return outputs.idFor(rows, player.outputDeviceId()) ?: WatchOutputs.ID_PHONE
    }

    /** Moves the sound to `id`, then tells the watch what is in use: never an optimistic value. */
    private suspend fun selectOutput(
        link: WatchChannel,
        id: Int,
    ) {
        val rows = outputs.list(player.castDevices.value, stream.running)
        val picked = rows.firstOrNull { it.id == id }
        if (picked == null) {
            sendOutputs(link)
            return
        }
        // The picker's row is the user's choice, not the stream's state: a paused song keeps the watch's row filled.
        watchSelected = picked.kind == WatchProtocol.OUT_WATCH
        when (picked.kind) {
            WatchProtocol.OUT_WATCH -> startWatchStream()
            WatchProtocol.OUT_CAST -> {
                stopWatchStream()
                player.castDevices.value.getOrNull(id - 100)?.let { player.castTo(it) }
            }
            WatchProtocol.OUT_EARPHONES -> {
                stopWatchStream()
                player.disconnectCast()
                // The platform keeps media on the headset while it is connected: the A2DP route is what really
                // decides, and the device is named on the track as well for the platform to follow.
                outputs.routeToEarphones(true)
                routeTo(picked.device)
            }
            else -> {
                stopWatchStream()
                player.disconnectCast()
                // The speaker is only reachable with A2DP off; naming it alone is a hint Android may ignore.
                outputs.routeToEarphones(false)
                routeTo(picked.device ?: outputs.speaker())
            }
        }
        // The row's own action above already opened or closed the stream: the page must not open it a second time.
        sendOutputs(link, reopen = false)
        // The AudioTrack names its routed device a moment after it is asked to move, so the answer above can still be
        // the old row. The phone's own outputs are told again once the route has settled, and the result is logged:
        // that line is what says whether the sound really moved.
        if (picked.kind != WatchProtocol.OUT_WATCH) {
            scope.launch {
                delay(ROUTE_SETTLE_MS)
                if (picked.kind != WatchProtocol.OUT_CAST &&
                    picked.device != null &&
                    player.outputDeviceId() != picked.device.id
                ) {
                    // The AudioTrack did not take the hint (a sink rebuilt under it, or the platform kept the old
                    // route): name the device once more, this time on the track that is playing now.
                    routeTo(picked.device)
                    delay(ROUTE_SETTLE_MS)
                }
                val settled = outputs.list(player.castDevices.value, stream.running)
                val at = outputs.idFor(settled, player.outputDeviceId())
                sendOutputs(link)
                Log.i(TAG, "output $id settled on ${at ?: WatchOutputs.ID_PHONE} (device ${player.outputDeviceId()})")
            }
        }
    }

    /** Puts the phone's own audio on one device: its speaker, or the headset the row means. */
    private suspend fun routeTo(device: AudioDeviceInfo?) {
        // The player lives on the main thread, like every other remote call.
        withContext(Dispatchers.Main.immediate) { player.setOutputDeviceFromRemote(device) }
    }

    /**
     * The watch is the output: the player keeps decoding (it is the source), the phone's own sink is muted so the room
     * does not hear the song twice, and the tap starts feeding the stream.
     */
    private suspend fun startWatchStream() {
        if (stream.running) return
        // A pause keeps the phone's own sink muted, so only the first start saves the level it has to give back.
        if (mutedVolume == null) {
            mutedVolume = player.volume.value
            withContext(Dispatchers.Main.immediate) { player.setVolumeFromRemote(0f) }
        }
        // A stream is about thirty block frames a second, each answered: the default interval is not enough for that.
        channel?.linkSpeed(true)
        stream.open()
    }

    /**
     * Opens the watch's speaker again, even with a stream loop still alive waiting for credits: a speaker the loader
     * closed, or one that never opened, answers no credit, so the loop alone cannot bring the sound back.
     */
    private suspend fun reopenWatchStream() {
        stream.stop()
        startWatchStream()
    }

    /**
     * The song's play state while the watch is the output. A pause must silence the watch at once: the link already
     * holds about a second of sound for it, so the stream stops and the watch is told to close its speaker. Play opens
     * it again from block 0, which is what `ready` means on both sides.
     */
    private suspend fun followPlayback() {
        player.isPlaying.collectLatest { playing ->
            // Media3 drops `isPlaying` while it buffers: only a pause that lasts is worth a restart.
            delay(PLAY_SETTLE_MS)
            if (!watchSelected) return@collectLatest
            if (playing && !stream.running) {
                startWatchStream()
            } else if (!playing && stream.running) {
                stopWatchStream()
            }
        }
    }

    private suspend fun stopWatchStream() {
        if (!stream.running) return
        stream.stop()
        channel?.linkSpeed(false)
        // The watch keeps its speaker open (and reports credit every 250 ms) until it hears so: a stream stopped only
        // on this side would come back on the next credit.
        channel?.let { link -> runCatching { link.send(WatchProtocol.audioStop()) } }
        val restore = mutedVolume
        mutedVolume = null
        if (restore != null) withContext(Dispatchers.Main.immediate) { player.setVolumeFromRemote(restore) }
    }

    private suspend fun sendCategories(link: WatchChannel) {
        var root = book.root()
        if (root == null) {
            // The build at connect time can fail (a slow home request, a database still opening): try once more
            // before telling the watch there is nothing.
            buildContent()
            root = book.root()
        }
        if (root == null) {
            Log.w(TAG, "no categories to send: the node book is empty")
            return
        }
        val categories = WatchNodeBook.rootCategories(root, kinds)
        Log.i(TAG, "sending ${categories.size} root categories")
        send(link, WatchProtocol.categories(categories), "categories")
    }

    private suspend fun sendList(
        link: WatchChannel,
        nodeId: Int,
    ) {
        var node = book.node(nodeId)
        if (node == null) {
            node = runCatching { content?.loadChild(nodeId) }.getOrNull()
            node?.let(book::put)
        }
        if (node == null || node.notReady) {
            Log.w(TAG, "browse rejected: node $nodeId is ${if (node == null) "missing" else "not ready"}")
            send(link, WatchProtocol.listNone(nodeId, WatchProtocol.CODE_NOT_READY), "list not ready")
            return
        }
        val rows = node.shown
        send(link, WatchProtocol.listBegin(node.id, node.kind.wire, rows.size, node.title), "list begin")
        var start = 0
        while (start < rows.size) {
            val chunk = rows.drop(start).take(WatchProtocol.rowsPerFrame())
            val frame = WatchProtocol.items(node.id, start, chunk.map(::row))
            if (frame.isEmpty()) break
            send(link, frame, "list items $start")
            start += chunk.size
        }
        send(link, WatchProtocol.listEnd(node.id, rows.size), "list end")
    }

    private fun row(entry: Entry): WatchProtocol.Row =
        when (entry) {
            is Entry.Track -> WatchProtocol.Row(entry.title, entry.artist, entry.colour, null)
            is Entry.Folder -> WatchProtocol.Row(entry.title, entry.artist, entry.colour, entry.node)
        }

    /**
     * The controller's queue page: the first [WatchProtocol.MAX_ITEMS] entries of the phone's queue and the one that
     * plays. No artwork colour is fetched here: twenty covers would stall the link, and the page does not tint rows.
     */
    private suspend fun sendQueue(link: WatchChannel) {
        val songs = player.queueSongs.value.take(WatchProtocol.MAX_ITEMS)
        val current = player.queueState.value.currentIndex.coerceIn(0, (songs.size - 1).coerceAtLeast(0))
        Log.i(TAG, "sending queue: ${songs.size} entries, current $current")
        send(link, WatchProtocol.queueBegin(songs.size, current), "queue begin")
        var start = 0
        while (start < songs.size) {
            val chunk = songs.drop(start).take(WatchProtocol.rowsPerFrame())
            send(link, WatchProtocol.queueItems(start, chunk.map(::queueRow)), "queue items $start")
            start += chunk.size
        }
    }

    private fun queueRow(song: SongItem): WatchProtocol.Row =
        WatchProtocol.Row(
            title = song.customTitle ?: song.title,
            artist = song.artists.joinToString(", ") { it.name },
            colour = 0,
            node = null,
        )

    /** The watch tapped a queue entry: play that position in the queue the phone already has. */
    private fun playQueue(
        link: WatchChannel,
        index: Int,
    ) {
        val songs = player.queueSongs.value
        val song = songs.getOrNull(index)
        if (song == null) {
            Log.w(TAG, "queue play rejected: no entry $index of ${songs.size}")
            scope.launch { send(link, WatchProtocol.ack(WatchProtocol.ACK_REFUSED), "play ack") }
            return
        }
        Log.i(TAG, "queue play: index=$index song=${song.id}")
        scope.launch {
            try {
                withContext(Dispatchers.Main.immediate) { player.skipToQueueItem(index) }
                // The ack only goes out once that entry really plays, as for a tap in a list.
                val switched =
                    withTimeoutOrNull(QUEUE_SWITCH_MS) { player.currentSong.first { it?.id == song.id } } != null
                send(
                    link,
                    WatchProtocol.ack(if (switched) WatchProtocol.ACK_PLAYING else WatchProtocol.ACK_NO_SWITCH),
                    "play ack",
                )
                // The current entry moved: the page's filled row follows it.
                if (switched) sendQueue(link)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                Log.w(TAG, "queue play failed: index=$index", error)
                runCatching { send(link, WatchProtocol.ack(WatchProtocol.ACK_NO_SWITCH), "play ack") }
            }
        }
    }

    /**
     * A name typed on the watch. The search itself runs off the link loop (a network round trip would stall the
     * heartbeat) and its answer is an ordinary list for `SEARCH_NODE`, so the watch draws and taps it like any node.
     */
    private fun search(
        link: WatchChannel,
        query: String,
    ) {
        searchJob?.cancel()
        searchJob =
            scope.launch {
                Log.i(TAG, "search: $query")
                val node = content?.search(query)
                if (node == null) {
                    Log.w(TAG, "search failed: no results for \"$query\"")
                    send(link, WatchProtocol.listNone(WatchProtocol.SEARCH_NODE, WatchProtocol.CODE_ERROR), "search failed")
                    return@launch
                }
                book.put(node)
                sendList(link, WatchProtocol.SEARCH_NODE)
            }
    }

    // ---- bundled packages ----

    /** The two packages this APK carries: the watch app, and the App Loader the app needs. */
    private class Bundled(
        val target: WatchInstallTarget,
        val asset: String,
        val label: String,
        val kind: Int,
    )

    private fun bundled(target: WatchInstallTarget): Bundled =
        when (target) {
            WatchInstallTarget.APP -> Bundled(target, PACKAGE_ASSET, "Metrolist", WatchInstall.KIND_APP)
            WatchInstallTarget.LOADER -> Bundled(target, LOADER_ASSET, "App Loader", WatchInstall.KIND_LOADER)
        }

    private fun setInstallState(
        target: WatchInstallTarget,
        message: String,
        percent: Int? = null,
        running: Boolean = true,
    ) {
        WatchLinkState.update {
            it.copy(
                installTarget = target,
                installMessage = message,
                installPercent = percent,
                installRunning = running,
            )
        }
    }

    /** `App Loader 2026-11-27` for a loader, `Metrolist 0.13.0` for the app. */
    private fun packageTitle(
        packaged: Bundled,
        header: WatchInstall.Header,
    ): String =
        if (packaged.kind == WatchInstall.KIND_LOADER) {
            "${packaged.label} ${WatchInstall.loaderDate(header.version)}"
        } else {
            "${packaged.label} ${WatchInstall.versionText(header.version)}"
        }

    /** The apps the watch reports in slots 0..7, by package name, so an upgrade stays in its slot. */
    private suspend fun appSlots(link: WatchChannel): Map<Int, String> {
        val used = HashMap<Int, String>()
        for (slot in 0 until WatchInstall.SLOTS) {
            val reply = link.call(FirmwareChannel.INFO, byteArrayOf(slot.toByte())) ?: continue
            if (reply.size > 1 && reply[0].toInt() == 0) {
                used[slot] =
                    try {
                        WatchInstall.parseHeader(reply.copyOfRange(1, minOf(reply.size, 1 + WatchInstall.HEADER_SIZE))).name
                    } catch (_: Exception) {
                        "unknown"
                    }
            }
        }
        return used
    }

    /** The loader in slot L, if the watch has one: its version is a build date. */
    private suspend fun installedLoaderVersion(link: WatchChannel): Int? {
        val reply = link.call(FirmwareChannel.INFO, byteArrayOf(WatchInstall.LOADER_SLOT.toByte())) ?: return null
        if (reply.size <= 1 || reply[0].toInt() != 0) return null
        return runCatching {
            WatchInstall.parseHeader(reply.copyOfRange(1, minOf(reply.size, 1 + WatchInstall.HEADER_SIZE))).version
        }.getOrNull()
    }

    /**
     * Uploads one of the packages bundled in this APK with the same INFO/BEGIN/DATA/END flow as `wp2apps install`.
     *
     * The app goes to its own slot or the first free one; the loader only ever goes to slot L (`0xFF`), which no app
     * package can take. The stub validates the image before it commits, so a truncated upload is refused rather than
     * written; the loader is never downgraded, because a watch on a newer loader keeps it.
     */
    private suspend fun runInstall(
        link: WatchChannel,
        target: WatchInstallTarget,
    ) {
        val packaged = bundled(target)
        setInstallState(target, "Preparing ${packaged.label} package")
        try {
            val data = assets.open(packaged.asset).use { it.readBytes() }
            val header = WatchInstall.parsePackage(data)
            if (header.kind != packaged.kind) {
                throw IllegalStateException("${packaged.asset} is not the package this button installs")
            }
            if (link.mtuBytes() < 160) {
                throw IllegalStateException("the watch kept a ${link.mtuBytes()}-byte MTU; retry after it settles")
            }

            setInstallState(target, "Checking watch firmware")
            val stub = link.call(FirmwareChannel.INFO, byteArrayOf(WatchInstall.STUB_SLOT.toByte()))
            if (stub != null && stub.isNotEmpty() && stub[0].toInt() != 0 && stub[0].toInt() != 1) {
                throw IllegalStateException(
                    "watch refused firmware check: " + WatchInstall.statusName(stub[0].toInt() and 255),
                )
            }
            WatchInstall.stubAbiMinor(stub ?: ByteArray(0))?.let { offered ->
                if (header.abiMinor > offered) {
                    throw IllegalStateException(
                        "watch stub is too old: package needs ABI minor ${header.abiMinor}, stub offers $offered",
                    )
                }
            }

            val slot =
                if (packaged.kind == WatchInstall.KIND_LOADER) {
                    val installed = installedLoaderVersion(link)
                    if (installed != null && installed > header.version) {
                        throw IllegalStateException(
                            "the watch already runs the newer loader " + WatchInstall.loaderDate(installed),
                        )
                    }
                    WatchInstall.LOADER_SLOT
                } else {
                    WatchInstall.chooseSlot(header.name, appSlots(link))
                        ?: throw IllegalStateException("no free slot; remove an app on the watch first")
                }
            val where = if (slot == WatchInstall.LOADER_SLOT) "slot L" else "slot $slot"
            val what = packageTitle(packaged, header)
            setInstallState(target, "Uploading $what to $where", 0)

            val begin =
                link.call(
                    FirmwareChannel.BEGIN,
                    byteArrayOf(slot.toByte()) + WatchInstall.u32le(data.size.toLong()) + WatchInstall.u32le(WatchInstall.crc32(data)),
                ) ?: throw IllegalStateException("watch did not answer BEGIN")
            if (begin[0].toInt() != 0) {
                throw IllegalStateException(WatchInstall.statusName(begin[0].toInt() and 255))
            }

            var offset = 0
            var lastPercent = 0
            while (offset < data.size) {
                val count = minOf(WatchInstall.MAX_DATA, data.size - offset)
                val part = data.copyOfRange(offset, offset + count)
                val reply =
                    link.call(
                        FirmwareChannel.DATA,
                        WatchInstall.u32le(offset.toLong()) + part,
                    ) ?: throw IllegalStateException("upload stalled after $offset bytes")
                if (reply[0].toInt() != 0) {
                    throw IllegalStateException(WatchInstall.statusName(reply[0].toInt() and 255))
                }
                if (reply.size < 5) throw IllegalStateException("short DATA reply from the watch")
                val acked = WatchInstall.le32(reply, 1)
                if (acked != (offset + count).toLong()) {
                    throw IllegalStateException("watch expects offset $acked, sent ${offset + count}")
                }
                offset += count
                val percent = offset * 100 / data.size
                if (percent >= lastPercent + 10 || offset == data.size) {
                    lastPercent = percent
                    setInstallState(target, "Uploading $what to $where", percent)
                }
            }

            val end = link.call(FirmwareChannel.END, byteArrayOf(0))
                ?: throw IllegalStateException("watch did not answer END")
            if (end[0].toInt() != 0) {
                throw IllegalStateException(WatchInstall.statusName(end[0].toInt() and 255))
            }

            setInstallState(target, "Verifying $what")
            val verify = link.call(FirmwareChannel.INFO, byteArrayOf(slot.toByte()))
            val installed =
                verify?.takeIf { it.size > 1 && it[0].toInt() == 0 }
                    ?.let { WatchInstall.parseHeader(it.copyOfRange(1, minOf(it.size, 1 + WatchInstall.HEADER_SIZE))) }
            if (installed == null || installed.name != header.name || installed.version != header.version) {
                throw IllegalStateException(
                    "watch reports $where as " +
                        (installed?.let { "${it.name} ${WatchInstall.versionText(it.version)}" } ?: "empty"),
                )
            }
            val done = "Installed $what to $where"
            setInstallState(target, done, running = false)
            Log.i(TAG, done)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            Log.w(TAG, "watch ${packaged.asset} install failed", error)
            setInstallState(
                target,
                "Install failed: ${error.message ?: error.javaClass.simpleName}",
                running = false,
            )
        }
    }

    // ---- commands ----

    private suspend fun play(
        link: WatchChannel,
        nodeId: Int,
        index: Int,
    ) {
        var node = book.node(nodeId)
        if (node == null) {
            // A reconnect clears the book; rebuild once before rejecting, so a tap right after a reconnect works.
            Log.w(TAG, "play: node $nodeId is missing; rebuilding the watch book once")
            buildContent()
            node = book.node(nodeId)
            if (node == null) {
                Log.w(TAG, "play rejected: node $nodeId is still missing after the rebuild")
                send(link, WatchProtocol.ack(WatchProtocol.ACK_REFUSED), "play ack")
                return
            }
        }
        // The watch sends the index of the row it drew, including any folder rows before the song. Keep that
        // mapping instead of filtering folders first, which silently shifted the selected song in mixed lists.
        val visible = node.entries.take(WatchProtocol.MAX_ITEMS)
        val selectedEntry = visible.getOrNull(index)
        if (selectedEntry !is Entry.Track) {
            Log.w(TAG, "play rejected: node $nodeId row $index is not a song")
            send(link, WatchProtocol.ack(WatchProtocol.ACK_REFUSED), "play ack")
            return
        }
        val songs = visible.filterIsInstance<Entry.Track>().map { it.song }
        val songIndex = visible.take(index).count { it is Entry.Track }
        // An album's track list queues the rest of the album behind the song that was tapped.
        val albumTitle = if (node.fromAlbum) node.title else null
        if (songIndex !in songs.indices || songs[songIndex].id != selectedEntry.song.id) {
            Log.w(TAG, "play rejected: node $nodeId row $index mapped to queue index $songIndex")
            send(link, WatchProtocol.ack(WatchProtocol.ACK_REFUSED), "play ack")
            return
        }
        Log.i(TAG, "play: node=$nodeId index=$index")
        scope.launch {
            try {
                val selected = songs[songIndex]
                if (selected.isUnavailable) {
                    Log.w(TAG, "play refused: node=$nodeId index=$songIndex is unavailable")
                    send(link, WatchProtocol.ack(WatchProtocol.ACK_REFUSED), "play ack")
                    return@launch
                }
                // The watch owns this replacement: it must beat every interceptor and always start playing.
                AndroidDeviceConnect.manager.remote.let { remote ->
                    Log.i(TAG, "device connect: active=" + remote.isActive + " following=" + remote.isFollowing)
                }
                Log.i(TAG, "play requested: node=$nodeId row=$index queueIndex=$songIndex song=${selected.id}")
                // The ack only goes out when the requested song really became the current one, so the watch's
                // "Playing..." tells the truth about the whole chain: frame received, processed, playback switched.
                val switched = player.playSongFromWatch(selected)
                // The queue is the list the watch just saw: the other search matches, or the rest of the album.
                val queueTitle = if (nodeId == WatchProtocol.SEARCH_NODE) "Search" else albumTitle
                if (switched && queueTitle != null) {
                    player.setQueueTitleFromRemote(queueTitle)
                    player.replaceUpcomingQueueFromRemote(songs.drop(songIndex + 1))
                }
                Log.i(TAG, "play " + if (switched) "confirmed" else "NOT confirmed: song=${selected.id}")
                send(link, WatchProtocol.ack(if (switched) WatchProtocol.ACK_PLAYING else WatchProtocol.ACK_NO_SWITCH), "play ack")
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                Log.w(TAG, "play failed: node=$nodeId index=$songIndex", error)
                runCatching { send(link, WatchProtocol.ack(WatchProtocol.ACK_NO_SWITCH), "play ack") }
            }
        }
    }

    private fun setLiked(on: Boolean) {
        val song = player.currentSong.value
        if (song == null) {
            Log.w(TAG, "like rejected: no current track")
            return
        }
        if (SongLibraryState.isInLibrary(song) != on) SongLibraryState.toggle(song)
    }

    // ---- Android plumbing ----

    private fun bondedWatch(): BluetoothDevice? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.BLUETOOTH_CONNECT) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            setPhase(WatchLinkPhase.NO_PERMISSION)
            return null
        }
        val adapter = (getSystemService(BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter ?: return null
        val bonded = runCatching { adapter.bondedDevices?.toList().orEmpty() }.getOrDefault(emptyList())
        val saved = WatchSettings.address(this)
        return bonded.firstOrNull { it.address == saved }
            ?: bonded.firstOrNull { it.name?.contains("watch", ignoreCase = true) == true }
    }

    private fun setPhase(
        phase: WatchLinkPhase,
        detail: String? = null,
    ) {
        WatchLinkState.update { it.copy(phase = phase, detail = detail, deviceName = deviceName) }
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, NOTIFICATION_TITLE, NotificationManager.IMPORTANCE_LOW).apply {
                description = "Keeps the watch connected while Metrolist runs in the background."
                setShowBadge(false)
            },
        )
    }

    private fun startInForeground() {
        // start() runs again on every visible or playing change; the notification is already up then.
        if (inForeground) return
        inForeground = true
        val notification: Notification =
            NotificationCompat
                .Builder(this, CHANNEL_ID)
                .setContentTitle(NOTIFICATION_TITLE)
                .setContentText("Connected to your watch")
                .setSmallIcon(com.metrolist.android.R.mipmap.ic_launcher)
                .setOngoing(true)
                .setPriority(NotificationCompat.PRIORITY_LOW)
                .setContentIntent(
                    android.app.PendingIntent.getActivity(
                        this,
                        0,
                        Intent(this, MainActivity::class.java),
                        android.app.PendingIntent.FLAG_IMMUTABLE,
                    ),
                ).build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    companion object {
        private const val TAG = "MetrolistWatch"

        /** The shortest gap between two now-playing frames while the watch plays the stream. */
        private const val NOW_MS = 3_000L

        /** How long the AudioTrack has to report the device it moved to before the watch is told which row is in use. */
        private const val ROUTE_SETTLE_MS = 900L

        /** How long a play-state change has to last before the stream follows it (Media3 blips while buffering). */
        private const val PLAY_SETTLE_MS = 250L
        private const val CHANNEL_ID = "metrolist_watch_link"
        private const val NOTIFICATION_ID = 0x77A7
        private const val NOTIFICATION_TITLE = "Metrolist watch link"
        private const val PACKAGE_ASSET = "metrolist.wp2app"
        private const val LOADER_ASSET = "loader.wp2app"

        /** How long a queue tap has to become the current song before the watch is told it did not switch. */
        private const val QUEUE_SWITCH_MS = 5_000L

        private const val ACTION_START = "com.metrolist.music.action.WATCH_LINK_START"
        private const val ACTION_STOP = "com.metrolist.music.action.WATCH_LINK_STOP"
        private const val ACTION_RECONNECT = "com.metrolist.music.action.WATCH_LINK_RECONNECT"
        private const val ACTION_INSTALL = "com.metrolist.music.action.WATCH_LINK_INSTALL"
        private const val ACTION_INSTALL_LOADER = "com.metrolist.music.action.WATCH_LINK_INSTALL_LOADER"
        private const val ACTION_VISIBLE = "com.metrolist.music.action.WATCH_LINK_VISIBLE"
        private const val EXTRA_VISIBLE = "visible"

        /** How long the loop sleeps when nothing can wake it sooner. */
        private const val LINK_POLL_MS = 5_000L

        /** A watch app that sent nothing for this long is not being used: the link may park again. */
        private const val WATCH_IDLE_MS = 60_000L

        /** How long Test connection keeps the link up with nothing playing. */
        private const val TEST_HOLD_MS = 60_000L

        /** Turns the switch on and starts holding the link. */
        fun start(context: Context) {
            WatchSettings.setEnabled(context, true)
            WatchLinkState.update { it.copy(enabled = true, phase = WatchLinkPhase.CONNECTING, detail = null) }
            intent(context, ACTION_START)
        }

        /** Turns the switch off and drops the link. */
        fun stop(context: Context) {
            WatchSettings.setEnabled(context, false)
            WatchLinkState.reset()
            context.stopService(Intent(context, WatchLinkService::class.java))
        }

        /** Test connection: drops the current link and opens a fresh one. */
        fun reconnect(context: Context) {
            if (!WatchSettings.enabled(context)) {
                start(context)
                return
            }
            intent(context, ACTION_RECONNECT)
        }

        /**
         * Metrolist itself is on screen (or left it): the link is held while it is, so the watch app gets an
         * answer the moment its user opens it, and is dropped again when the app is closed with nothing playing.
         */
        fun visible(
            context: Context,
            shown: Boolean,
        ) {
            if (!WatchSettings.enabled(context)) return
            val service = Intent(context, WatchLinkService::class.java).setAction(ACTION_VISIBLE).putExtra(EXTRA_VISIBLE, shown)
            // Leaving the screen is sent from onStop, where a foreground-service start would be refused or crash.
            if (shown) {
                ContextCompat.startForegroundService(context, service)
            } else {
                runCatching { context.startService(service) }
            }
        }

        /** Starts or queues an install of the bundled Metrolist watch package from Settings → Watch. */
        fun install(context: Context) {
            if (!WatchSettings.enabled(context)) {
                start(context)
            }
            intent(context, ACTION_INSTALL)
        }

        /** Starts or queues an install of the bundled App Loader into slot L, from Settings → Watch. */
        fun installLoader(context: Context) {
            if (!WatchSettings.enabled(context)) {
                start(context)
            }
            intent(context, ACTION_INSTALL_LOADER)
        }

        private fun intent(
            context: Context,
            action: String,
        ) {
            val service = Intent(context, WatchLinkService::class.java).setAction(action)
            ContextCompat.startForegroundService(context, service)
        }
    }
}
