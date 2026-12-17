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
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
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

    @Volatile private var artJob: Job? = null

    @Volatile private var wantArt = false

    @Volatile private var softCover = false
    private var sendingCover: ArtworkColours.Sample? = null
    private var sendingBlur = false
    private var searchJob: Job? = null
    private var installRequest: WatchInstallTarget? = null

    /** Where this phone can play, for the watch's "Play on" page. */
    private val routeLock = Mutex()
    private val outputs by lazy { WatchOutputs(this) }

    /** The phone's player into the watch's speaker, while the watch is the output. */
    private val stream by lazy {
        WatchStream(
            send = { frame -> channel?.send(frame).let { it != null && it >= 0 } },
            onStopped = ::streamStopped,
            onMissingSource = {
                withContext(Dispatchers.Main.immediate) {
                    if (watchSelected && player.isPlaying.value && player.duration.value > 0) {
                        val position = player.currentPositionMs()
                        if (position in 1L until player.duration.value) player.seekToFromRemote(position)
                    }
                }
            },
            onBuffering = { busy -> WatchLinkState.update { it.copy(buffering = busy) } },
        )
    }

    @Volatile private var appActive = false
    private var lastRetry = 0L

    private fun streamStopped() {
        val link = channel ?: return
        scope.launch {
            routeLock.withLock {
                if (link !== channel || !watchSelected || stream.running || !player.isPlaying.value) return@withLock
                // A busy speaker or a burst of stale seek replies need not tear down GATT.
                val now = SystemClock.elapsedRealtime()
                verifiedAt = 0L
                when {
                    !link.connected || !watchAppOpen(link) -> {
                        endSession(link)
                    }

                    lastRetry == 0L || now - lastRetry > 15000L -> {
                        lastRetry = now
                        startWatchStream()
                    }

                    else -> {
                        withContext(Dispatchers.Main.immediate) { player.setPlayingFromRemote(false) }
                        send(link, WatchProtocol.audioStop(), "stop after stall")
                        WatchLinkState.update { it.copy(routeFailed = true) }
                    }
                }
            }
        }
    }

    /**
     * The user picked the watch as the output. Kept apart from [WatchStream.running], which is false while the song is
     * paused: the picker must still fill the watch's row then.
     */
    @Volatile
    private var watchSelected = false

    // Main-thread ownership of the local mute spans a handoff to another device.
    private var mutedForWatch = false

    private fun muteLocal(muted: Boolean) {
        mutedForWatch = muted
        player.setWatchOutput(muted)
    }

    /** The last now-playing frame, and when: a repeat of it is not worth a frame while the stream runs. */
    @Volatile private var lastNow: WatchProtocol.NowPlaying? = null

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
    private var nowCover = ArtworkColours.Sample(0)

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
        // A sticky restart has no visible caller. Android may have killed a parked
        // process for memory, and promotion here would crash it again.
        if (intent == null || intent.action == ACTION_STOP) {
            stopSelfResult(startId)
            return START_NOT_STICKY
        }
        if (intent.action == ACTION_VISIBLE) {
            onScreen = intent.getBooleanExtra(EXTRA_VISIBLE, true)
            if (!onScreen) {
                if (linkJob == null) stopSelfResult(startId)
                return START_NOT_STICKY
            }
        }
        if (!ready || !WatchSettings.enabled(this) || !ensureForeground()) {
            stopSelfResult(startId)
            return START_NOT_STICKY
        }
        when (intent.action) {
            ACTION_RECONNECT -> reconnect()
            ACTION_INSTALL -> requestInstall(WatchInstallTarget.APP)
            ACTION_INSTALL_LOADER -> requestInstall(WatchInstallTarget.LOADER)
        }
        if (linkJob?.isActive != true) linkJob = scope.launch { followLink() }
        return START_NOT_STICKY
    }

    private fun ensureForeground(): Boolean {
        if (inForeground) return true
        inForeground = tryWatchStart { startInForeground() }
        return inForeground
    }

    /**
     * Holds the link while [linkWanted] is true: playing songs, the app on screen, the watch app open on the watch,
     * the watch as the output, a recent watch session, an install or a test. Between two uses it keeps *searching*
     * instead of parking: every [PROBE_MS] the phone tries a short link, and the watch's loader answers whether the
     * app is open on the watch. If it is, the session attaches and the link is kept; otherwise the attempt is
     * dropped until the next probe. The foreground service (and its notification) stays while the switch is on.
     */
    private suspend fun followLink() {
        while (currentCoroutineContext().isActive) {
            if (linkWanted()) {
                if (connectJob?.isActive != true) {
                    if (!withContext(Dispatchers.Main.immediate) { ensureForeground() }) {
                        stopSelf()
                        return
                    }
                    connectJob = scope.launch { runLink() }
                }
                // Wakes at once when playback stops; the timeout covers the slower reasons (the app leaving the
                // screen, the watch going quiet, the test running out), which the next check notices.
                if (player.isPlaying.value) {
                    withTimeoutOrNull(LINK_POLL_MS) { player.isPlaying.first { !it } }
                } else {
                    delay(LINK_POLL_MS)
                }
                continue
            }
            if (!WatchSettings.enabled(this)) {
                withContext(Dispatchers.Main.immediate) { park() }
                stopSelf()
                return
            }
            // Probe mode: keep searching in the background, holding nothing.
            if (!withContext(Dispatchers.Main.immediate) { ensureForeground() }) {
                stopSelf()
                return
            }
            setPhase(WatchLinkPhase.STANDBY, detail = "Searching for the watch")
            var waited = 0L
            while (waited < PROBE_MS && !linkWanted()) {
                delay(LINK_POLL_MS)
                waited += LINK_POLL_MS
            }
            if (linkWanted()) continue
            connectJob = scope.launch { runLink() }
            // Long enough for an in-range watch to connect and its loader to answer the app-open ping.
            delay(PROBE_HOLD)
            if (!linkWanted()) {
                connectJob?.cancel()
                connectJob?.join()
                connectJob = null
                if (WatchLinkState.status.value.phase == WatchLinkPhase.ERROR) {
                    setPhase(WatchLinkPhase.STANDBY, detail = "Searching for the watch")
                }
            }
        }
    }

    private fun linkWanted(): Boolean {
        if (!WatchSettings.enabled(this)) return false
        if (player.isPlaying.value || onScreen || appActive || watchSelected) return true
        if (WatchLinkState.status.value.pendingRoute != null) return true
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

    // Losing a private output must never send a playing song to the phone speaker.
    private fun releaseWatch() {
        if (!watchSelected && !mutedForWatch) return
        watchSelected = false
        player.setPlayingFromRemote(false)
        muteLocal(false)
    }

    private fun reconnect() {
        if (ready) releaseWatch()
        stream.stop()
        connectJob?.cancel()
        connectJob = null
        installJob?.cancel()
        installJob = null
        installRequest = null
        channel?.let { runCatching { it.close() } }
        channel = null
        forcedUntil = SystemClock.elapsedRealtime() + TEST_HOLD_MS
    }

    private fun stopLink() {
        if (ready) releaseWatch()
        stream.stop()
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
        WatchLinkState.update {
            if (WatchSettings.enabled(this)) {
                WatchLinkStatus(enabled = true, phase = WatchLinkPhase.STANDBY)
            } else {
                WatchLinkStatus()
            }
        }
        inForeground = false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    override fun onDestroy() {
        stopLink()
        scope.cancel()
        super.onDestroy()
    }

    // ---- the link ----

    private suspend fun runLink() {
        var backoff = 1_000L
        while (currentCoroutineContext().isActive) {
            val device =
                try {
                    bondedWatch()?.also { deviceName = it.name }
                } catch (_: SecurityException) {
                    // Bluetooth permission can be revoked between discovery and the name lookup.
                    deviceName = null
                    setPhase(WatchLinkPhase.NO_PERMISSION)
                    null
                }
            if (device == null) {
                if (WatchLinkState.status.value.phase != WatchLinkPhase.NO_PERMISSION) {
                    setPhase(WatchLinkPhase.ERROR, detail = "No bonded watch. Pair it once in Nothing X.")
                }
                delay(15_000)
                continue
            }
            setPhase(WatchLinkPhase.CONNECTING)
            var link: WatchChannel? = null
            try {
                link = WatchChannel(this, device)
                link.open()
                verifiedAt = 0L
                appActive = false
                lastRetry = 0L
                wantArt = false
                channel = link
                WatchSettings.setAddress(this, device.address)
                setPhase(WatchLinkPhase.CONNECTED)
                lastNow = null
                buildContent()
                if (watchAppOpen(link)) {
                    // The app is open on the watch even though no frame has arrived (it opened before the phone
                    // connected): attach as if its hello had come in, so the probe keeps this link.
                    attachPlayer(link, fresh = true)
                    lastNow = null
                    sendNow(link, snapshot())
                    send(link, "M1Y".encodeToByteArray(), "artwork preference")
                }
                backoff = 1_000L
                coroutineScope {
                    launch { publishState(link) }
                    launch { followPlayback() }
                    launch {
                        var previous = player.volume.value
                        player.volume.collect { level ->
                            if (level == previous) return@collect
                            previous = level
                            if (watchSelected && stream.volume != level) {
                                stream.volume = level.coerceIn(0f, 1f)
                                if (stream.running) send(link, WatchProtocol.audioVolume((level * 100).roundToInt()), "volume")
                            }
                        }
                    }
                    launch { ticker(link) }
                    launch { pollEvents(link) }
                    launch {
                        WatchLinkState.routeRequests.collect { choice ->
                            if (channel !== link || WatchLinkState.status.value.installRunning) return@collect
                            if (choice == null) {
                                val open = stream.running || watchAppOpen(link)
                                WatchLinkState.update { it.copy(canStream = open, routeFailed = false) }
                                updateRoutes()
                            } else {
                                selectOutput(link, choice.id, choice)
                            }
                        }
                    }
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
                if (link != null && channel === link) {
                    if (appActive && currentCoroutineContext().isActive) {
                        forcedUntil = SystemClock.elapsedRealtime() + WATCH_IDLE_MS
                    }
                    appActive = false
                    artJob?.cancel()
                    withContext(kotlinx.coroutines.NonCancellable) { stream.stopAndJoin() }
                    withContext(kotlinx.coroutines.NonCancellable + Dispatchers.Main.immediate) {
                        if (channel === link) releaseWatch()
                    }
                    if (channel === link) channel = null
                    WatchLinkState.update {
                        it.copy(routes = emptyList(), selectedRoute = null, pendingRoute = null, canStream = false, lastFrameAt = 0L)
                    }
                }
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
            val cover = song?.let { s -> runCatching { content?.coverOf(s) }.getOrNull() } ?: ArtworkColours.Sample(0)
            nowCover = cover
            nowPlaying(song, playing, position, duration, volume, cover)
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
        var lastProbeSlot = -1
        var probeAfter = 0L
        var missed = 0
        while (currentCoroutineContext().isActive) {
            // Background discovery needs fewer radio wakeups than a live controller.
            delay(if (link.metrolistSlot == null) 1000L else 250L)
            check(link.connected) { "Watch disconnected" }
            // While audio flows the block frames themselves flush the watch's own frames (the stub drains after every
            // host frame, and the loader kicks it as soon as the app sends), so this poll is only for an idle link.
            // A PING during the stream is worse than useless: it is a frame on the same characteristic, and a block
            // whose write it got in the way of is 30 ms of the song the watch never plays. The one exception is a
            // stream with nothing to hand over: the watch's own frames (a stop, the crown) can only arrive on a frame
            // from here, so without this PING they would wait for the next block.
            if (WatchLinkState.status.value.installRunning || (stream.running && !stream.idle())) continue
            // A camera or other memory-intensive app can leave GATT nominally connected
            // while no replies arrive. Let runLink replace the dead session.
            val reply = runCatching { link.ping() }.getOrNull()
            if (reply == null) {
                check(++missed < 2) { "Watch stopped responding" }
                continue
            }
            missed = 0
            runCatching {
                val status = reply
                // A force close can drop the final leave command.
                val available = status.first != 255 && status.second and 2 == 0
                if (!available) lastProbeSlot = -1
                if (link.metrolistSlot != null && (!available || link.metrolistSlot != status.first)) {
                    routeLock.withLock {
                        if (channel === link && link.metrolistSlot != null) {
                            link.metrolistSlot = null
                            endSession(link)
                        }
                    }
                } else if (available && link.metrolistSlot == null && !WatchLinkState.status.value.installRunning &&
                    (lastProbeSlot != status.first || SystemClock.elapsedRealtime() >= probeAfter)
                ) {
                    // Keep polling events, but avoid reading an unrelated app's header every 250 ms.
                    lastProbeSlot = status.first
                    probeAfter = SystemClock.elapsedRealtime() + 5000L
                    if (watchAppOpen(link)) {
                    // The app is open on the watch even though no frame has arrived (it opened before the phone
                    // connected): attach as if its hello had come in, so the probe keeps this link.
                    attachPlayer(link, fresh = true)
                    lastNow = null
                    sendNow(link, snapshot())
                    send(link, "M1Y".encodeToByteArray(), "artwork preference")
                }
                }
            }.onFailure { Log.w(TAG, "watch event poll failed", it) }
        }
    }

    // Called under routeLock. A closed app cannot retain a live audio sink.
    private suspend fun endSession(link: WatchChannel) {
        appActive = false
        verifiedAt = 0L
        wantArt = false
        artJob?.cancel()
        withContext(Dispatchers.Main.immediate) { releaseWatch() }
        link.metrolistSlot = null
        stopWatchStream()
        WatchLinkState.update { it.copy(canStream = false, lastFrameAt = 0L, buffering = false) }
        updateRoutes()
    }

    private suspend fun attachPlayer(
        link: WatchChannel,
        fresh: Boolean,
    ) = routeLock.withLock {
        if (link !== channel || (appActive && !fresh) || link.metrolistSlot == null) return@withLock
        if (fresh && watchSelected) {
            // A previous session may have vanished without sending a goodbye.
            withContext(Dispatchers.Main.immediate) { player.setPlayingFromRemote(false) }
            stopWatchStream()
        }
        appActive = true
        lastRetry = 0L
        withContext(Dispatchers.Main.immediate) {
            if (link === channel && !watchSelected &&
                restoreWatchOutput(
                    WatchSettings.prefersWatch(this@WatchLinkService),
                    player.isPlaying.value,
                    player.castState.value.isConnected,
                )
            ) {
                stream.volume = player.volume.value
                watchSelected = true
                muteLocal(true)
            }
        }
        send(link, "M1!".encodeToByteArray(), "playback controls")
        sendOutputs(link)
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
        if (link !== channel) return
        if (command !is WatchProtocol.Command.StreamLeave && link.metrolistSlot == null && !watchAppOpen(link)) return
        Log.i(TAG, "watch command: $command")
        try {
            WatchLinkState.update { it.copy(lastFrameAt = System.currentTimeMillis(), canStream = true) }
            when (command) {
                WatchProtocol.Command.AppOpened -> {
                    attachPlayer(link, fresh = true)
                    lastNow = null
                    sendNow(link, snapshot())
                    return
                }

                is WatchProtocol.Command.SetPlaying -> {
                    routeLock.withLock {
                        if (channel !== link || !appActive) return@withLock
                        // A focus interruption can leave an old sender waiting on the previous audio sink.
                        if (watchSelected && command.playing && !player.isPlaying.value) {
                            stopWatchStream()
                            lastRetry = 0L
                        }
                        withContext(Dispatchers.Main.immediate) { player.setPlayingFromRemote(command.playing) }
                        if (watchSelected) {
                            if (!command.playing) {
                                stopWatchStream()
                            } else if (player.isPlaying.value && !stream.running) {
                                startWatchStream()
                            }
                        }
                    }
                    // Confirm redundant taps as well. The state flow publishes subsequent changes.
                    lastNow = null
                    sendNow(link, snapshot())
                    return
                }

                is WatchProtocol.Command.Artwork -> {
                    attachPlayer(link, fresh = false)
                    softCover = command.blur
                    wantArt = command.enabled
                    shareCover(link)
                    return
                }

                WatchProtocol.Command.Hello -> {
                    attachPlayer(link, fresh = false)
                    lastNow = null
                    sendNow(link, snapshot())
                    sendCategories(link)
                    // A heartbeat carries no play intent.
                }

                is WatchProtocol.Command.Browse -> {
                    if (command.node == WatchProtocol.ROOT_NODE) sendCategories(link) else sendList(link, command.node)
                }

                is WatchProtocol.Command.Play -> {
                    play(link, command.node, command.index)
                }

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

                is WatchProtocol.Command.Like -> {
                    setLiked(command.on)
                }

                is WatchProtocol.Command.Volume -> {
                    withContext(Dispatchers.Main.immediate) {
                        player.setVolumeFromRemote((command.level / 100f).coerceIn(0f, 1f))
                    }
                }

                WatchProtocol.Command.Queue -> {
                    sendQueue(link)
                }

                is WatchProtocol.Command.QueuePlay -> {
                    playQueue(link, command.index)
                }

                is WatchProtocol.Command.Search -> {
                    search(link, command.query)
                }

                WatchProtocol.Command.Outputs -> {
                    sendOutputs(link, discover = true)
                }

                WatchProtocol.Command.RecoverSpeaker -> {
                    routeLock.withLock {
                        // Requests sent during prebuffering can arrive after a seek already reopened the speaker.
                        if (watchSelected && player.isPlaying.value && (!stream.running || stream.buffered())) reopenWatchStream()
                    }
                }

                is WatchProtocol.Command.Seek -> {
                    withContext(Dispatchers.Main.immediate) {
                        val duration = player.duration.value
                        if (duration > 0) {
                            lastNow = null
                            player.seekToFromRemote(duration * command.percent / 100)
                        }
                    }
                }

                is WatchProtocol.Command.SelectOutput -> {
                    selectOutput(link, command.id)
                }

                WatchProtocol.Command.Ready -> {
                    Unit
                }

                // A late acknowledgement must never restart playback.

                is WatchProtocol.Command.WatchVolume -> {
                    if (watchSelected) {
                        stream.volume = command.level / 100f
                        withContext(Dispatchers.Main.immediate) { player.setVolumeFromRemote(stream.volume) }
                    }
                }

                WatchProtocol.Command.StreamLeave -> {
                    routeLock.withLock {
                        if (channel === link) endSession(link)
                    }
                }
            }
            // Authoritative state after every command: the watch never keeps an optimistic value.
            if (command !is WatchProtocol.Command.Hello &&
                command !is WatchProtocol.Command.Browse &&
                command !is WatchProtocol.Command.Queue &&
                command !is WatchProtocol.Command.Search &&
                // The service updates its position asynchronously. A snapshot here would echo
                // the old position and throttle the new one during speaker playback.
                command !is WatchProtocol.Command.Seek &&
                command !is WatchProtocol.Command.SelectOutput &&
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
            cover = nowCover,
        )

    private fun nowPlaying(
        song: SongItem?,
        playing: Boolean,
        position: Long,
        duration: Long,
        volume: Float,
        cover: ArtworkColours.Sample,
    ): WatchProtocol.NowPlaying =
        WatchProtocol.NowPlaying(
            playing = playing,
            liked = song != null && SongLibraryState.isInLibrary(song),
            hasTrack = song != null,
            positionPercent = if (duration > 0L) ((position * 100L) / duration).toInt().coerceIn(0, 100) else 0,
            // While the watch plays the stream, the phone's own sink is muted and the level the user sees on the watch
            // is the stream's, set by the watch's crown.
            volumePercent = (if (watchSelected) stream.volume else volume).times(100f).roundToInt().coerceIn(0, 100),
            title = song?.let { it.customTitle ?: it.title }.orEmpty(),
            artist = song?.artists?.joinToString(", ") { it.name }.orEmpty(),
            colour = cover.colour,
            cover = cover.rows,
            durationSeconds = (duration / 1000L).coerceIn(0L, 65535L).toInt(),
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
            last.copy(positionPercent = now.positionPercent, volumePercent = now.volumePercent) == now
        ) {
            return
        }
        val changed = last?.title != now.title || last.artist != now.artist || last.cover != now.cover || last.colour != now.colour
        if (changed) artJob?.cancel()
        lastNow = now
        lastNowAt = at
        send(link, WatchProtocol.nowPlaying(now), "now playing")
        // Separate extension so older watches can still parse the exact-length M1S frame.
        if (last == null || last.title != now.title || last.artist != now.artist ||
            last.durationSeconds != now.durationSeconds || last.cover != now.cover
        ) {
            val seconds = now.durationSeconds
            send(link, WatchProtocol.duration(seconds, now.cover), "duration")
        }
        if (changed) {
            val cover = nowCover
            if (cover.rows == now.cover && cover.colour == now.colour && cover.roles.isNotEmpty()) {
                send(link, WatchProtocol.theme(cover.roles), "player theme")
            }
            shareCover(link)
        }
    }

    // One row at a time. Defer during seeks, priming and audio backlog.
    @Synchronized
    private fun shareCover(link: WatchChannel) {
        if (link !== channel) return
        val sample = nowCover
        if (wantArt && artJob?.isActive == true && sendingCover === sample && sendingBlur == softCover) return
        artJob?.cancel()
        if (!wantArt) return
        val pixels = sample.pixels ?: return
        val blur = softCover
        sendingCover = sample
        sendingBlur = blur
        artJob =
            scope.launch {
                val background = if (blur) WatchProtocol.blurredCover(pixels) else null
                val rows = if (blur) 1 else 48
                for (row in 0 until rows) {
                    // The queue may never empty on slower links. A blur is only one frame.
                    var waits = 0
                    while (stream.running && !stream.idle() && !stream.artworkWindow()) {
                        if (stream.buffered() && (blur || waits >= 8)) break
                        if (blur && waits >= 20) break
                        waits++
                        if (channel !== link || !wantArt || nowCover !== sample) return@launch
                        delay(60)
                    }
                    if (channel !== link || !wantArt || nowCover !== sample) break
                    val packet = background ?: WatchProtocol.thumbnailRow(pixels, row)
                    if (link.send(packet) < 0) {
                        delay(350)
                        if (channel !== link || !wantArt || nowCover !== sample) break
                        if (!blur && stream.running && !stream.idle() && !stream.buffered()) break
                        if (link.send(packet) < 0) break
                    }
                    if (stream.running && !blur) delay(90)
                }
            }
    }

    /** One frame to the watch; a failure is logged, never thrown at the link loop. */
    private suspend fun send(
        link: WatchChannel,
        frame: ByteArray,
        what: String,
    ) {
        runCatching {
            if (link.send(frame) < 0 && link.metrolistSlot != null) Log.w(TAG, "Watch did not accept $what")
        }.onFailure { Log.w(TAG, "sending $what failed (${frame.size} B)", it) }
    }

    @Volatile private var verifiedAt = 0L

    /** Browsing outputs must never reset the active audio stream. */
    private suspend fun watchAppOpen(link: WatchChannel): Boolean {
        if (link.metrolistSlot != null && verifiedAt != 0L && SystemClock.elapsedRealtime() - verifiedAt < 1500L) return true
        val (slot, flags) = link.ping() ?: return false
        if (slot == 255 || flags and 2 != 0) return false
        val info = link.call(FirmwareChannel.INFO, byteArrayOf(slot.toByte())) ?: return false
        if (info.size < 1 + WatchInstall.HEADER_SIZE || info[0].toInt() != 0) return false
        return runCatching {
            WatchInstall.parseHeader(info.copyOfRange(1, 1 + WatchInstall.HEADER_SIZE)).name.equals("metrolist", true)
        }.getOrDefault(false).also {
            if (it) {
                link.metrolistSlot = slot
                verifiedAt = SystemClock.elapsedRealtime()
            }
        }
    }

    private fun updateRoutes(): List<WatchOutput> {
        val rows = outputs.list(player.castDevices.value, stream.running)
        val active = selectedOutput(rows)
        WatchLinkState.update { it.copy(routes = rows, selectedRoute = active) }
        return rows
    }

    private suspend fun sendOutputs(
        link: WatchChannel,
        discover: Boolean = false,
    ) {
        // Cast discovery puts mDNS and DLNA on the local network, which Android asks the user about (a plain watch
        // tap must never raise that). Look around only when the app may already use the local network; a receiver
        // found later shows up on the next answer, not on this one.
        if (discover && Settings.shared.castEnabled && AndroidDeviceConnect.canUseLocalNetwork(this)) {
            runCatching { player.startCastDiscovery() }
        }
        val rows = updateRoutes()
        send(link, WatchProtocol.outputs(selectedOutput(rows), rows.map { it.toProtocol() }), "outputs")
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
        requested: WatchOutput? = null,
    ) = routeLock.withLock {
        if (channel !== link) return@withLock
        val rows = updateRoutes()
        val picked = rows.firstOrNull { it.id == id }
        if (picked == null || selectedOutput(rows) == id ||
            (requested != null && (requested.name != picked.name || requested.device?.id != picked.device?.id))
        ) {
            if (picked != null && id == WatchOutputs.ID_WATCH && watchSelected &&
                player.isPlaying.value && !stream.running
            ) {
                lastRetry = 0L
                startWatchStream()
            }
            if (picked != null && requested == null && selectedOutput(rows) == id) {
                WatchSettings.rememberWatch(this, id == WatchOutputs.ID_WATCH)
            }
            sendOutputs(link)
            return@withLock
        }
        WatchLinkState.update { it.copy(pendingRoute = id, routeFailed = false) }
        val leavingWatch = watchSelected && picked.kind != WatchProtocol.OUT_WATCH
        try {
            switchRoute(link, picked, requested != null)
        } finally {
            if (channel === link) {
                updateRoutes()
                val actual = WatchLinkState.status.value.selectedRoute
                if (actual == id) WatchSettings.rememberWatch(this, id == WatchOutputs.ID_WATCH)
                if (leavingWatch && !watchSelected) {
                    // Keep local audio muted through the entire handoff. If a headset or
                    // receiver disappeared, pause before releasing the local sink.
                    withContext(kotlinx.coroutines.NonCancellable + Dispatchers.Main.immediate) {
                        if (channel === link) {
                            if (actual != id) player.setPlayingFromRemote(false)
                            muteLocal(false)
                        }
                    }
                }
                WatchLinkState.update { it.copy(pendingRoute = null, routeFailed = actual != id) }
            }
        }
    }

    private suspend fun switchRoute(
        link: WatchChannel,
        picked: WatchOutput,
        fromPhone: Boolean,
    ) {
        val id = picked.id
        if (fromPhone && id == WatchOutputs.ID_WATCH && !watchAppOpen(link)) {
            WatchLinkState.update { it.copy(canStream = false) }
            return
        }
        // disconnectCast restores the receiver position (zero when there is no receiver).
        if (picked.kind != WatchProtocol.OUT_CAST && player.castState.value.isConnected) {
            player.disconnectCast()
            withTimeoutOrNull(3500L) { player.castState.first { !it.isConnected } } ?: return
        }
        // The picker's row is the user's choice, not the stream's state: a paused song keeps the watch's row filled.
        if (picked.kind == WatchProtocol.OUT_WATCH && !watchSelected) {
            appActive = true
            stream.volume = player.volume.value
        }
        watchSelected = picked.kind == WatchProtocol.OUT_WATCH
        when (picked.kind) {
            WatchProtocol.OUT_WATCH -> {
                // Selecting the output and filling its buffer are separate. Keep the link
                // reader free to process pause, seek and volume while the speaker primes.
                lastRetry = 0L
                if (player.isPlaying.value) {
                    startWatchStream()
                } else {
                    withContext(Dispatchers.Main.immediate) { muteLocal(true) }
                }
            }

            WatchProtocol.OUT_CAST -> {
                stopWatchStream()
                player.castDevices.value
                    .getOrNull(id - 100)
                    ?.let { player.castTo(it) }
            }

            WatchProtocol.OUT_EARPHONES -> {
                stopWatchStream()
                // The platform keeps media on the headset while it is connected: the A2DP route is what really
                // decides, and the device is named on the track as well for the platform to follow.
                outputs.routeToEarphones(true)
                routeTo(picked.device)
            }

            else -> {
                stopWatchStream()
                // The speaker is only reachable with A2DP off; naming it alone is a hint Android may ignore.
                outputs.routeToEarphones(false)
                routeTo(picked.device ?: outputs.speaker())
            }
        }
        // Poll actual routing only while it is changing. No delayed job can reapply an old request.
        val timeout = if (picked.kind == WatchProtocol.OUT_CAST) 5000L else 1400L
        withTimeoutOrNull(timeout) {
            while (channel === link && selectedOutput(outputs.list(player.castDevices.value, stream.running)) != id) {
                delay(70)
            }
        }
        if (channel === link) sendOutputs(link)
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
        if (stream.running || !watchSelected || !appActive) return
        channel?.linkSpeed(true)
        withContext(Dispatchers.Main.immediate) {
            if (watchSelected) {
                if (player.isPlaying.value) {
                    WatchLinkState.update { it.copy(routeFailed = false) }
                    stream.open()
                }
                muteLocal(true)
            }
        }
    }

    /**
     * Opens the watch's speaker again, even with a stream loop still alive waiting for credits: a speaker the loader
     * closed, or one that never opened, answers no credit, so the loop alone cannot bring the sound back.
     */
    private suspend fun reopenWatchStream() {
        stream.stopAndJoin()
        startWatchStream()
    }

    /**
     * The song's play state while the watch is the output. A pause must silence the watch at once: the link already
     * holds about a second of sound for it, so the stream stops and the watch is told to close its speaker. Play opens
     * it again from block 0, which is what `ready` means on both sides.
     */
    private suspend fun followPlayback() {
        player.isPlaying.collect { playing ->
            if (!playing) delay(PLAY_SETTLE_MS)
            routeLock.withLock {
                if (!watchSelected || playing != player.isPlaying.value) return@withLock
                if (playing) startWatchStream() else stopWatchStream()
            }
        }
    }

    private suspend fun stopWatchStream() {
        val active = stream.running
        stream.stopAndJoin()
        channel?.linkSpeed(false)
        if (!active) return
        // The watch keeps its speaker open (and reports credit every 250 ms) until it hears so: a stream stopped only
        // on this side would come back on the next credit.
        channel?.let { link ->
            runCatching { link.send(WatchProtocol.audioStop()) }
        }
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
        val current =
            player.queueState.value.currentIndex
                .coerceIn(0, (songs.size - 1).coerceAtLeast(0))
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

            val end =
                link.call(FirmwareChannel.END, byteArrayOf(0))
                    ?: throw IllegalStateException("watch did not answer END")
            if (end[0].toInt() != 0) {
                throw IllegalStateException(WatchInstall.statusName(end[0].toInt() and 255))
            }

            setInstallState(target, "Verifying $what")
            val verify = link.call(FirmwareChannel.INFO, byteArrayOf(slot.toByte()))
            val installed =
                verify
                    ?.takeIf { it.size > 1 && it[0].toInt() == 0 }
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

    // The background search cadence: a probe every PROBE_MS, held PROBE_HOLD so an in-range watch can connect and
    // its loader can answer whether the app is open on the watch.
    private const val PROBE_MS = 15_000L
    private const val PROBE_HOLD = 6_000L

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
                dispatch(context, service)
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

        private fun dispatch(
            context: Context,
            service: Intent,
        ) {
            if (!tryWatchStart { ContextCompat.startForegroundService(context, service) }) {
                WatchLinkState.update { it.copy(phase = WatchLinkPhase.STANDBY, pendingRoute = null) }
            }
        }

        private fun intent(
            context: Context,
            action: String,
        ) {
            val service = Intent(context, WatchLinkService::class.java).setAction(action)
            dispatch(context, service)
        }
    }
}

// ForegroundServiceStartNotAllowedException is an IllegalStateException.
// Both the caller and the service can lose eligibility during a lifecycle change.
internal inline fun tryWatchStart(start: () -> Unit): Boolean =
    try {
        start()
        true
    } catch (_: IllegalStateException) {
        false
    } catch (_: SecurityException) {
        false
    }

// Never take an active song or cast session away from its existing output.
internal fun restoreWatchOutput(
    preferred: Boolean,
    playing: Boolean,
    casting: Boolean,
): Boolean = preferred && !playing && !casting
