/*
 * Metrolist Project (C) 2026
 * Licensed under GPL-3.0 | See git history for contributors
 */

package com.metrolist.android.watch

import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

class WatchStreamTest {
    @Test
    fun deniedBackgroundStartCanRetryFromForeground() {
        assertEquals(false, tryWatchStart { throw IllegalStateException("background") })
        assertEquals(false, tryWatchStart { throw SecurityException("permission") })
        assertTrue(tryWatchStart { })
    }

    private suspend fun until(condition: () -> Boolean) {
        withTimeout(3000) { while (!condition()) delay(10) }
    }

    @Test
    fun handoffAndSeekOpenOnceEach() =
        runBlocking {
            val frames = CopyOnWriteArrayList<ByteArray>()
            val recoveries = AtomicInteger()
            val stream =
                WatchStream(
                    send = { frames.add(it) },
                    onMissingSource = { recoveries.incrementAndGet() },
                )

            fun opens() = frames.count { it[2] == 'o'.code.toByte() }

            fun starts() = frames.count { it[2] == 'a'.code.toByte() && it[3].toInt() == 0 && it[4].toInt() == 0 }

            fun feed() {
                val pcm = ShortArray(14400) { (it % 200).toShort() }
                WatchAudioTap.write(pcm, pcm.size)
            }
            try {
                stream.open()
                until { opens() == 1 }
                WatchAudioTap.configure(48000, 1)
                feed()
                until { starts() == 1 }
                feed()
                until { stream.buffered() }
                assertEquals(1, opens())
                WatchAudioTap.flush()
                until { opens() == 2 }
                feed()
                until { starts() == 2 }
                feed()
                until { stream.buffered() }
                assertEquals(2, opens())
                assertEquals(0, recoveries.get())
            } finally {
                stream.stop()
            }
        }

    @Test
    fun missingSourceRetriesOnceAndStopCancelsRetry() =
        runBlocking {
            val retries = AtomicInteger()
            val stream = WatchStream(send = { true }, onMissingSource = { retries.incrementAndGet() })
            try {
                stream.open()
                until { retries.get() == 1 }
                delay(1000)
                assertTrue(stream.running)
                assertEquals(1, retries.get())
                stream.open()
                stream.stop()
                delay(1000)
                assertEquals(1, retries.get())
            } finally {
                stream.stop()
            }
        }

    @Test
    fun closingDuringAnAudioWriteDrainsItBeforeReopening() =
        runBlocking {
            val writes = AtomicInteger()
            val starts = AtomicInteger()
            val unexpectedStops = AtomicInteger()
            val stream =
                WatchStream(
                    send = { frame ->
                        if (frame[2] == 'a'.code.toByte()) {
                            if (frame[3].toInt() == 0 && frame[4].toInt() == 0) starts.incrementAndGet()
                            writes.incrementAndGet()
                            try {
                                delay(500)
                            } finally {
                                writes.decrementAndGet()
                            }
                        }
                        true
                    },
                    onStopped = { unexpectedStops.incrementAndGet() },
                )
            try {
                repeat(3) { cycle ->
                    stream.open()
                    WatchAudioTap.configure(48000, 1)
                    WatchAudioTap.write(ShortArray(14400) { 500 }, 14400)
                    until { starts.get() > cycle }
                    stream.stopAndJoin()
                    assertEquals(0, writes.get())
                    assertEquals(false, stream.running)
                    assertEquals(false, stream.buffered())
                }
                assertEquals(0, unexpectedStops.get())
            } finally {
                stream.stopAndJoin()
            }
        }
}
