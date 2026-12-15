/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import java.io.ByteArrayOutputStream
import java.text.Normalizer
import kotlin.math.min

/**
 * The `M1` link between the CMF Watch Pro 2 app (`apps/metrolist` in the CMF workspace) and this fork.
 *
 * The wire format is ASCII, one kind byte, then fixed fields; a frame is at most 128 bytes. The watch names a node
 * to browse and an item to play, and this side answers with what it has. Nothing here touches the account, a token,
 * a cookie or a file path: only names the user already sees, colours and play state cross the link.
 *
 * Keep this file free of Android imports: it is covered by host unit tests.
 */
internal object WatchProtocol {
    const val MAX_MESSAGE = 128
    const val MAX_ITEMS = 20

    /** Root categories on one `C` frame: the app's own shelves fit in eight (see [categories]). */
    const val MAX_ROOT = 8
    const val MAX_TITLE = 34
    const val MAX_ARTIST = 20
    const val MAX_NAME = 20

    const val ROOT_NODE = 0
    const val KIND_FOLDER = 0
    const val KIND_SONGS = 1

    const val FLAG_PLAYING = 0x01
    const val FLAG_LIKED = 0x02
    const val FLAG_HAS_TRACK = 0x04

    const val CODE_EMPTY = 0
    const val CODE_ERROR = 1
    const val CODE_NOT_READY = 2

    const val CMD_TOGGLE = 0
    const val CMD_NEXT = 1
    const val CMD_PREV = 2

    /** The node a search's results are streamed as. It is never part of the browse tree. */
    const val SEARCH_NODE = 250

    /** `O` kinds: what an output is. The watch draws the second line of the row from it. */
    const val OUT_PHONE = 0
    const val OUT_EARPHONES = 1
    const val OUT_CAST = 2
    const val OUT_WATCH = 3

    /** Output rows on one `O`: 128 bytes with 20-byte names. */
    const val MAX_OUTPUTS = 6

    /** ADPCM codes in one `a` block: 3 header + 119 code bytes, 5 frame bytes: 127, under the 128 the channel takes. */
    const val STREAM_CODES = 119

    /** One output of the phone: its speaker, a Bluetooth device, a Cast receiver, or this watch. */
    internal data class Output(
        val id: Int,
        val kind: Int,
        val name: String,
        /** RGB565, little endian on the wire: the row's dot. */
        val colour: Int,
    )

    /** How many of the phone's best matches the watch is shown. */
    const val MAX_SEARCH = 5

    /** The longest query the watch's keyboard sends; an `f` frame is far under [MAX_MESSAGE] with it. */
    const val MAX_QUERY = 40

    private val MAGIC_A = 'M'.code.toByte()
    private val MAGIC_B = '1'.code.toByte()

    private val HELLO = '?'.code.toByte()
    private val BROWSE = 'b'.code.toByte()
    private val PLAY = 'p'.code.toByte()
    private val TRANSPORT = 't'.code.toByte()
    private val LIKE = 'l'.code.toByte()
    private val VOLUME = 'v'.code.toByte()
    private val QUEUE_REQ = 'q'.code.toByte()
    private val QUEUE_PLAY = 'j'.code.toByte()
    private val SEARCH = 'f'.code.toByte()

    /** Where the sound plays: the watch asks for the list, then names one. */
    private val OUTPUTS_REQ = 'y'.code.toByte()

    /** The stream to the watch's own speaker: its readiness, its volume, its goodbye. */
    private val READY = 'R'.code.toByte()
    private val WATCH_VOLUME = 'V'.code.toByte()
    private val STREAM_LEAVE = 's'.code.toByte()

    private val NOW = 'S'.code.toByte()
    private val CATEGORIES = 'C'.code.toByte()
    private val LIST_BEGIN = 'B'.code.toByte()
    private val ITEMS = 'I'.code.toByte()
    private val LIST_END = 'E'.code.toByte()
    private val LIST_NONE = 'X'.code.toByte()
    private val QUEUE = 'Q'.code.toByte()
    private val QUEUE_ITEMS = 'J'.code.toByte()
    private val HEARTBEAT = 'H'.code.toByte()
    private val ACK = 'K'.code.toByte()

    /** The output list, and the watch's own speaker: open, blocks, volume, stop. */
    private val OUTPUTS = 'O'.code.toByte()
    private val STREAM_OPEN = 'o'.code.toByte()
    private val STREAM_BLOCK = 'a'.code.toByte()
    private val STREAM_VOLUME = 'v'.code.toByte()
    private val STREAM_STOP = 'c'.code.toByte()

    /** `K` ack codes sent to the watch after a play command. */
    const val ACK_PLAYING = 0
    const val ACK_REFUSED = 1
    const val ACK_NO_SWITCH = 2

    /** One root category, or one folder entry. */
    internal data class Category(
        val id: Int,
        val kind: Int,
        val name: String,
        /** RGB565, little endian on the wire. */
        val colour: Int,
    )

    /** One row of a list. */
    internal data class Row(
        val title: String,
        val artist: String,
        val colour: Int,
        /** A folder's node id, or `null` for a song. */
        val node: Int?,
    )

    internal data class NowPlaying(
        val playing: Boolean,
        val liked: Boolean,
        val hasTrack: Boolean,
        /** 0..=100. */
        val positionPercent: Int,
        /** 0..=100. */
        val volumePercent: Int,
        val title: String,
        val artist: String,
        /** The dark theme's primary colour in RGB565; 0 when there is none. */
        val colour: Int,
        val durationSeconds: Int = 0,
        val cover: Long = 0L,
    )

    /** What the watch asked for. */
    internal sealed interface Command {
        data class Artwork(
            val enabled: Boolean,
            val blur: Boolean = false,
        ) : Command

        data object Hello : Command

        data object AppOpened : Command

        data class SetPlaying(
            val playing: Boolean,
        ) : Command

        data class Browse(
            val node: Int,
        ) : Command

        data class Play(
            val node: Int,
            val index: Int,
        ) : Command

        data class Transport(
            val command: Int,
        ) : Command

        data class Like(
            val on: Boolean,
        ) : Command

        data class Volume(
            val level: Int,
        ) : Command

        /** The controller's queue page: send the current queue. */
        data object Queue : Command

        /** Play queue entry `index` of the queue the phone already has. */
        data class QueuePlay(
            val index: Int,
        ) : Command

        /** Search the library: answer with the best matches as list frames for [SEARCH_NODE]. */
        data class Search(
            val query: String,
        ) : Command

        /** The devices page opened: send the outputs. */
        data object Outputs : Command

        data object RecoverSpeaker : Command

        data class Seek(
            val percent: Int,
        ) : Command

        /** Play on output `id` (an `O` id). */
        data class SelectOutput(
            val id: Int,
        ) : Command

        /** The watch opened its speaker and wants blocks. */
        data object Ready : Command

        /** The watch's own volume, 0..=100, while it plays the stream. */
        data class WatchVolume(
            val level: Int,
        ) : Command

        /** The app left: stop sending to its speaker. */
        data object StreamLeave : Command
    }

    /**
     * Text as the watch can draw it. The watch's stock fonts have only printable ASCII, and a name the phone cut inside a
     * character is drawn as nothing at all, which is what made some search results look empty or wrong. So: typographic
     * quotes, dashes and the ellipsis become their ASCII forms, accents are folded away (`é` → `e`), everything the
     * watch has no glyph for (emoji, CJK, combining marks) is dropped, and runs of spaces collapse to one.
     */
    fun plain(text: String): String {
        val out = StringBuilder(text.length)
        for (ch in Normalizer.normalize(text, Normalizer.Form.NFD)) {
            val c =
                when (ch) {
                    '\u2018', '\u2019', '\u201A', '\u2032' -> '\''

                    '\u201C', '\u201D', '\u201E', '\u2033' -> '"'

                    '\u2013', '\u2014', '\u2010', '\u2011', '\u2212' -> '-'

                    '\u00D7' -> 'x'

                    // Unusual spaces are still spaces: they only become 0x20, never a missing word break.
                    '\u00A0', '\u2007', '\u2009', '\u200A', '\u202F' -> ' '

                    else -> ch
                }
            when {
                c.code in 0x20..0x7E -> {
                    out.append(c)
                }

                // One glyph the watch has no character for, but three dots read the same.
                ch == '\u2026' -> {
                    out.append("...")
                }

                else -> {}
            }
        }
        // Collapses the runs a dropped character can leave, and trims both ends.
        return out
            .toString()
            .split(' ')
            .filter { it.isNotEmpty() }
            .joinToString(" ")
    }

    /**
     * `text` as the watch can draw it ([plain]), clipped to at most `max` bytes without splitting a character.
     */
    fun clip(
        text: String,
        max: Int,
    ): ByteArray {
        val bytes = plain(text).toByteArray(Charsets.UTF_8)
        if (bytes.size <= max) return bytes
        var end = max
        while (end > 0 && (bytes[end].toInt() and 0xC0) == 0x80) end--
        return bytes.copyOf(end)
    }

    fun rgb565(colour: Int): Int {
        val r = (colour shr 16) and 0xFF
        val g = (colour shr 8) and 0xFF
        val b = colour and 0xFF
        return ((r shr 3) shl 11) or ((g shr 2) shl 5) or (b shr 3)
    }

    // Average a downsampled cover into four horizontal strips, top first.
    // Alpha is composited over black. No pixels leave the phone individually.
    fun coverRows(
        pixels: IntArray,
        width: Int,
        height: Int,
    ): Long {
        require(width > 0 && height > 0 && pixels.size == width * height)
        var rows = 0L
        for (band in 0..3) {
            val start = height * band / 4 * width
            val end = maxOf(start + width, height * (band + 1) / 4 * width)
            var r = 0L
            var g = 0L
            var b = 0L
            for (i in start until end) {
                val pixel = pixels[i]
                val a = (pixel ushr 24).toLong()
                r += ((pixel shr 16) and 255) * a
                g += ((pixel shr 8) and 255) * a
                b += (pixel and 255) * a
            }
            val scale = (end - start) * 255L
            val rgb = ((r / scale).toInt() shl 16) or ((g / scale).toInt() shl 8) or (b / scale).toInt()
            rows = rows or (rgb565(rgb).toLong() shl (16 * band))
        }
        return rows
    }

    // Reuse the four RGB565 slots in the duration frame. Avoid spending the
    // whole gradient on near-identical shades of the dominant cover color.
    fun gradientColors(
        swatches: List<Int>,
        tones: List<Int>,
    ): Long {
        val chosen = mutableListOf<Int>()
        for (color in swatches + tones) {
            if (chosen.size == 4) break
            if (chosen.none { other ->
                    var distance = 0
                    for (shift in 0..16 step 8) {
                        val d = ((color ushr shift) and 255) - ((other ushr shift) and 255)
                        distance += d * d
                    }
                    distance < 48 * 48
                }
            ) {
                chosen.add(color)
            }
        }
        return (0..3).fold(0L) { packed, i ->
            val color = chosen.getOrElse(i) { tones[i] }
            packed or (rgb565(color).toLong() shl (16 * i))
        }
    }

    // Reserved artwork row. Older players ignore rows outside the thumbnail.
    fun theme(roles: List<Int>): ByteArray {
        require(roles.size == 5)
        return ByteArray(14).apply {
            "M1Z".toByteArray().copyInto(this)
            this[3] = 254.toByte()
            roles.forEachIndexed { i, c ->
                this[4 + 2 * i] = c.toByte()
                this[5 + 2 * i] = (c ushr 8).toByte()
            }
        }
    }

    fun duration(
        seconds: Int,
        cover: Long,
    ): ByteArray {
        val frame = byteArrayOf(77, 49, 84, seconds.toByte(), (seconds shr 8).toByte())
        return if (cover == 0L) frame else frame + ByteArray(8) { (cover ushr (8 * it)).toByte() }
    }

    fun nowPlaying(now: NowPlaying): ByteArray {
        val title = clip(now.title, MAX_TITLE)
        val artist = clip(now.artist, MAX_ARTIST)
        var flags = 0
        if (now.playing) flags = flags or FLAG_PLAYING
        if (now.liked) flags = flags or FLAG_LIKED
        if (now.hasTrack) flags = flags or FLAG_HAS_TRACK
        val out = ByteArrayOutputStream(10 + title.size + artist.size)
        out.write(MAGIC_A.toInt())
        out.write(MAGIC_B.toInt())
        out.write(NOW.toInt())
        out.write(flags)
        out.write(now.positionPercent.coerceIn(0, 100))
        out.write(now.volumePercent.coerceIn(0, 100))
        out.write(title.size)
        out.write(title)
        out.write(artist.size)
        out.write(artist)
        writeU16(out, now.colour and 0xFFFF)
        return out.toByteArray()
    }

    fun categories(categories: List<Category>): ByteArray {
        val kept = categories.take(MAX_ROOT)
        // 4 header bytes, then 5 per category (id, kind, name length, colour: u16). The names share what is left, in
        // order: each takes what it needs and leaves one byte for every name after it. An even split cut "Quick picks"
        // to ten characters while "Explore" threw seven away, which is what truncated the shelves.
        val out = ByteArrayOutputStream(MAX_MESSAGE)
        out.write(MAGIC_A.toInt())
        out.write(MAGIC_B.toInt())
        out.write(CATEGORIES.toInt())
        out.write(kept.size)
        var room = (MAX_MESSAGE - 4 - kept.size * 5).coerceAtLeast(0)
        kept.forEachIndexed { index, category ->
            val after = kept.size - index - 1
            val name = clip(category.name, min(MAX_NAME, room - after).coerceAtLeast(0))
            out.write(category.id)
            out.write(category.kind)
            out.write(name.size)
            out.write(name)
            writeU16(out, category.colour and 0xFFFF)
            room -= name.size
        }
        return out.toByteArray()
    }

    fun listBegin(
        node: Int,
        kind: Int,
        total: Int,
        title: String,
    ): ByteArray {
        val name = clip(title, MAX_NAME)
        val out = ByteArrayOutputStream(8 + name.size)
        out.write(MAGIC_A.toInt())
        out.write(MAGIC_B.toInt())
        out.write(LIST_BEGIN.toInt())
        out.write(node)
        out.write(kind)
        out.write(total.coerceIn(0, 0xFF))
        out.write(name.size)
        out.write(name)
        return out.toByteArray()
    }

    /** One `I` frame: at most [MAX_ITEMS] rows, two at a time by the caller. */
    fun items(
        node: Int,
        start: Int,
        rows: List<Row>,
    ): ByteArray {
        val kept = rows.take(MAX_ITEMS - start).ifEmpty { return ByteArray(0) }
        val out = ByteArrayOutputStream(MAX_MESSAGE)
        out.write(MAGIC_A.toInt())
        out.write(MAGIC_B.toInt())
        out.write(ITEMS.toInt())
        out.write(node)
        out.write(start)
        out.write(kept.size)
        for (row in kept) {
            val title = clip(row.title, MAX_TITLE)
            val artist = clip(row.artist, MAX_ARTIST)
            out.write(title.size)
            out.write(title)
            out.write(artist.size)
            out.write(artist)
            writeU16(out, row.colour and 0xFFFF)
            out.write(row.node ?: NONE)
        }
        return out.toByteArray()
    }

    fun listEnd(
        node: Int,
        total: Int,
    ): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, LIST_END, node.toByte(), total.coerceIn(0, 0xFF).toByte())

    fun listNone(
        node: Int,
        code: Int,
    ): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, LIST_NONE, node.toByte(), code.coerceIn(0, 2).toByte())

    /** The queue starts: `total` entries follow (at most [MAX_ITEMS]), `current` plays. */
    fun queueBegin(
        total: Int,
        current: Int,
    ): ByteArray =
        byteArrayOf(
            MAGIC_A,
            MAGIC_B,
            QUEUE,
            total.coerceIn(0, MAX_ITEMS).toByte(),
            current.coerceIn(0, MAX_ITEMS - 1).toByte(),
        )

    /** One `J` frame: queue entries `start..start+n`, without a node id. */
    fun queueItems(
        start: Int,
        rows: List<Row>,
    ): ByteArray {
        val kept = rows.take(MAX_ITEMS - start).ifEmpty { return ByteArray(0) }
        val out = ByteArrayOutputStream(MAX_MESSAGE)
        out.write(MAGIC_A.toInt())
        out.write(MAGIC_B.toInt())
        out.write(QUEUE_ITEMS.toInt())
        out.write(start)
        out.write(kept.size)
        for (row in kept) {
            val title = clip(row.title, MAX_TITLE)
            val artist = clip(row.artist, MAX_ARTIST)
            out.write(title.size)
            out.write(title)
            out.write(artist.size)
            out.write(artist)
            writeU16(out, row.colour and 0xFFFF)
        }
        return out.toByteArray()
    }

    // Sample at the centre of each 6 px cell. Separable Gaussian, sigma 3 px,
    // truncated at three sigma. The integer weights keep RGB sums within Int.
    private val blurWeights =
        IntArray(18) { i ->
            val d = i - 8.5
            (128 * kotlin.math.exp(-d * d / 18.0) + 0.5).toInt()
        }

    // Row 255 carries the whole soft background. Skip the four corners outside the dial.
    fun blurredCover(pixels: ByteArray): ByteArray {
        require(pixels.size == 48 * 96)
        val out = ByteArray(124)
        "M1Z".encodeToByteArray().copyInto(out)
        out[3] = -1
        var at = 4
        for (y in 0..7) {
            for (x in 0..7) {
                if ((x == 0 || x == 7) && (y == 0 || y == 7)) continue
                var red = 0
                var green = 0
                var blue = 0
                var weight = 0
                for (dy in -8..9) {
                    for (dx in -8..9) {
                        val i = ((y * 6 + 2 + dy).coerceIn(0, 47) * 48 + (x * 6 + 2 + dx).coerceIn(0, 47)) * 2
                        val c = pixels[i].u8() or (pixels[i + 1].u8() shl 8)
                        val w = blurWeights[dx + 8] * blurWeights[dy + 8]
                        red += (c shr 11) * w
                        green += ((c shr 5) and 63) * w
                        blue += (c and 31) * w
                        weight += w
                    }
                }
                val rgb = ((red / weight) shl 11) or ((green / weight) shl 5) or (blue / weight)
                out[at++] = rgb.toByte()
                out[at++] = (rgb shr 8).toByte()
            }
        }
        return out
    }

    // One independently indexed 48-pixel RGB565 row per message.
    fun thumbnailRow(
        pixels: ByteArray,
        row: Int,
    ): ByteArray {
        require(pixels.size == 48 * 96 && row in 0..47)
        return byteArrayOf(MAGIC_A, MAGIC_B, 'Z'.code.toByte(), row.toByte()) +
            pixels.copyOfRange(row * 96, (row + 1) * 96)
    }

    fun heartbeat(): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, HEARTBEAT)

    /**
     * `O sel n (id kind nlen name colour:u16le)*`: where the sound can play and which one is in use. Names share what
     * the frame has left after the fixed fields, the way the root categories do, so a long list is cut rather than
     * dropped. `sel` is `NONE` while the phone has not decided.
     */
    fun outputs(
        selected: Int?,
        outputs: List<Output>,
    ): ByteArray {
        val kept = outputs.take(MAX_OUTPUTS)
        val out = ByteArrayOutputStream(MAX_MESSAGE)
        out.write(MAGIC_A.toInt())
        out.write(MAGIC_B.toInt())
        out.write(OUTPUTS.toInt())
        out.write(selected?.and(0xFF) ?: NONE)
        out.write(kept.size)
        var room = (MAX_MESSAGE - 5 - kept.size * 5).coerceAtLeast(0)
        kept.forEachIndexed { index, output ->
            val after = kept.size - index - 1
            val name = clip(output.name, min(MAX_NAME, room - after).coerceAtLeast(0))
            out.write(output.id and 0xFF)
            out.write(output.kind)
            out.write(name.size)
            out.write(name)
            writeU16(out, output.colour and 0xFFFF)
            room -= name.size
        }
        return out.toByteArray()
    }

    /** `o rate up`: open the watch's speaker. `up` streams at 2/3 of `rate` and the app interpolates. */
    fun audioOpen(
        rateKhz: Int,
        upsample: Boolean,
    ): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, STREAM_OPEN, rateKhz.toByte(), if (upsample) 1 else 0)

    /** `a seq block`: one IMA ADPCM block, at most [STREAM_CODES] codes (a 128-byte frame). */
    fun audioBlock(
        seq: Int,
        block: ByteArray,
    ): ByteArray {
        val out = ByteArray(5 + block.size)
        out[0] = MAGIC_A
        out[1] = MAGIC_B
        out[2] = STREAM_BLOCK
        out[3] = (seq and 0xFF).toByte()
        out[4] = ((seq shr 8) and 0xFF).toByte()
        block.copyInto(out, 5, 0, min(block.size, MAX_MESSAGE - 5))
        return out
    }

    fun audioVolume(percent: Int): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, STREAM_VOLUME, percent.coerceIn(0, 100).toByte())

    fun audioStop(): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, STREAM_STOP)

    /** Tells the watch what a play command did: switched, refused, or failed to switch. */
    fun ack(code: Int): ByteArray = byteArrayOf(MAGIC_A, MAGIC_B, ACK, code.toByte())

    /** The largest number of rows that still fits one `I` frame with full-length titles. */
    fun rowsPerFrame(): Int = 2

    /** A watch frame, or `null` when it is malformed or not ours. */
    fun parse(message: ByteArray): Command? {
        if (message.size < 3 || message.size > MAX_MESSAGE) return null
        if (message[0] != MAGIC_A || message[1] != MAGIC_B) return null
        return when (message[2]) {
            'Y'.code.toByte() -> {
                if (message.size != 4) return null
                val mode = message[3].u8()
                if (mode <= 2) Command.Artwork(mode != 0, mode == 2) else null
            }

            '!'.code.toByte() -> {
                if (message.size == 3) Command.AppOpened else null
            }

            '='.code.toByte() -> {
                if (message.size == 4 && message[3].u8() <= 1) Command.SetPlaying(message[3].u8() == 1) else null
            }

            HELLO -> {
                if (message.size == 3) Command.Hello else null
            }

            BROWSE -> {
                if (message.size == 4) Command.Browse(message[3].u8()) else null
            }

            PLAY -> {
                if (message.size == 5) Command.Play(message[3].u8(), message[4].u8()) else null
            }

            TRANSPORT -> {
                if (message.size == 4 && message[3].u8() in CMD_TOGGLE..CMD_PREV) {
                    Command.Transport(message[3].u8())
                } else {
                    null
                }
            }

            LIKE -> {
                if (message.size == 4 && message[3].u8() <= 1) Command.Like(message[3].u8() == 1) else null
            }

            VOLUME -> {
                if (message.size == 4 && message[3].u8() <= 100) Command.Volume(message[3].u8()) else null
            }

            QUEUE_REQ -> {
                if (message.size == 3) Command.Queue else null
            }

            QUEUE_PLAY -> {
                if (message.size == 4 && message[3].u8() < MAX_ITEMS) {
                    Command.QueuePlay(message[3].u8())
                } else {
                    null
                }
            }

            'r'.code.toByte() -> {
                if (message.size == 3) Command.RecoverSpeaker else null
            }

            'k'.code.toByte() -> {
                if (message.size == 4 && message[3].u8() <= 100) Command.Seek(message[3].u8()) else null
            }

            OUTPUTS_REQ -> {
                when (message.size) {
                    3 -> Command.Outputs
                    4 -> Command.SelectOutput(message[3].u8())
                    else -> null
                }
            }

            READY -> {
                if (message.size == 3) Command.Ready else null
            }

            WATCH_VOLUME -> {
                if (message.size == 4 && message[3].u8() <= 100) Command.WatchVolume(message[3].u8()) else null
            }

            STREAM_LEAVE -> {
                if (message.size == 3) Command.StreamLeave else null
            }

            SEARCH -> {
                // `f len query`: the length has to match the frame exactly, and an empty query is not a search.
                val length = if (message.size >= 4) message[3].u8() else -1
                if (length <= 0 || length > MAX_QUERY || message.size != 4 + length) {
                    null
                } else {
                    String(message, 4, length, Charsets.UTF_8).trim().takeIf { it.isNotEmpty() }?.let(Command::Search)
                }
            }

            else -> {
                null
            }
        }
    }

    const val NONE = 0xFF

    private fun Byte.u8(): Int = toInt() and 0xFF

    private fun writeU16(
        out: ByteArrayOutputStream,
        value: Int,
    ) {
        out.write(value and 0xFF)
        out.write((value shr 8) and 0xFF)
    }
}
