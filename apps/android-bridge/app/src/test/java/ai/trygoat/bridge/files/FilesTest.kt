package ai.trygoat.bridge.files

import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.security.MessageDigest

@RunWith(RobolectricTestRunner::class)
@Config(application = BridgeApplication::class)
class FilesTest {
    @get:Rule
    val temp = TemporaryFolder()

    private var nowMs = 1_000L
    private val folder by lazy { temp.root.resolve("inbox") }
    private val inbox by lazy { ShareInbox(folder) { nowMs } }
    private val saved = LinkedHashMap<String, ByteArray>()
    private val staging by lazy { temp.root.resolve("incoming") }
    private var duringSave: () -> Unit = {}
    private val timers = ArrayList<Pair<Long, () -> Unit>>()
    private val incoming by lazy {
        IncomingFile(
            staging,
            { name, content ->
                duringSave()
                name.also { saved[it] = content.readBytes() }
            },
            later = { delayMs, work -> timers.add(nowMs + delayMs to work) },
        ) { nowMs }
    }

    /** Moves the clock and runs what was due. */
    private fun pass(ms: Long) {
        nowMs += ms
        val due = timers.filter { it.first <= nowMs }
        timers.removeAll(due)
        due.forEach { it.second() }
    }

    /** Whether [work] ends although another thread is in the middle of something. */
    private fun endsMeanwhile(work: () -> Unit) {
        val thread = Thread(work).apply { start() }
        thread.join(5_000)
        assertFalse("waits for the lock", thread.isAlive)
    }

    private fun hash(bytes: ByteArray) = MessageDigest.getInstance("SHA-256").digest(bytes).hex()
    private fun code(work: () -> Unit) = (runCatching(work).exceptionOrNull() as BridgeException).code
    private fun refusal(work: () -> Unit) = (runCatching(work).exceptionOrNull() as ShareRefused).reason

    /** Endless zeros, for sizes no test should hold in memory. */
    private class Zeros(private var left: Long) : InputStream() {
        override fun read(): Int = if (left-- > 0) 0 else -1
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (left <= 0) return -1
            return minOf(len.toLong(), left).toInt().also { left -= it }
        }
    }

    @Test
    fun namesNeverCarryAPath() {
        assertEquals("passwd", SharedFileName.clean("../../etc/passwd"))
        assertEquals("b.txt", SharedFileName.clean("C:\\a\\b.txt"))
        assertEquals("env", SharedFileName.clean(".env"))
        assertEquals("file", SharedFileName.clean(".."))
        assertEquals("file", SharedFileName.clean(null))
        assertEquals("gpj.exe", SharedFileName.clean("\u202Egpj.exe"))
        assertEquals("보고서.pdf", SharedFileName.clean("보고서.pdf"))
        val long = SharedFileName.clean("가".repeat(500) + ".pdf")
        assertTrue(long.toByteArray().size <= 180 && long.endsWith(".pdf"))
    }

    @Test
    fun aSharedFileIsListedReadInPartsAndRemoved() {
        val bytes = ByteArray(10) { it.toByte() }
        val file = inbox.add("a/b.bin", bytes.inputStream())
        assertEquals("b.bin", file.name)
        assertEquals(hash(bytes), inbox.list().single().sha256)
        assertArrayEquals(bytes.copyOfRange(6, 10), inbox.chunk(file.id, 6, 100).second)
        assertEquals(0, inbox.chunk(file.id, 10, 100).second.size)
        assertEquals(ErrorCode.INVALID_PARAMS, code { inbox.chunk(file.id, 11, 1) })
        inbox.remove(file.id)
        assertTrue(inbox.list().isEmpty() && folder.listFiles()!!.isEmpty())
    }

    @Test
    fun aHostCannotNameAPathInsteadOfAnId() {
        temp.root.resolve("secret").writeText("x")
        for (id in listOf("../secret", "..", "", "a".repeat(32) + "/..", "A".repeat(32))) {
            assertEquals(id, ErrorCode.FILE_NOT_FOUND, code { inbox.chunk(id, 0, 10) })
            assertEquals(id, ErrorCode.FILE_NOT_FOUND, code { inbox.remove(id) })
        }
        assertTrue(temp.root.resolve("secret").exists())
    }

    @Test
    fun sizeAndNumberAreLimitedAndARefusedFileLeavesNothing() {
        assertEquals(ShareRefusal.TOO_LARGE, refusal { inbox.add("big", Zeros(ShareInbox.MAX_FILE_BYTES + 1)) })
        assertTrue(folder.listFiles()!!.isEmpty())
        val broken = object : InputStream() {
            override fun read(): Int = throw IOException("gone")
        }
        assertEquals(ShareRefusal.UNREADABLE, refusal { inbox.add("x", broken) })
        assertTrue(folder.listFiles()!!.isEmpty())
        repeat(ShareInbox.MAX_FILES) { inbox.add("f$it", byteArrayOf(1).inputStream()) }
        assertEquals(ShareRefusal.FULL, refusal { inbox.add("one more", byteArrayOf(1).inputStream()) })
        assertEquals(ShareInbox.MAX_FILES, inbox.list().size)
    }

    @Test
    fun aShareForOneComputerNeverReachesTheNext() {
        inbox.add("a", byteArrayOf(1).inputStream())
        val confirmed = inbox.pairing
        inbox.wipe()
        assertTrue(inbox.list().isEmpty())
        assertEquals(ShareRefusal.OTHER_COMPUTER, refusal { inbox.add("late", byteArrayOf(1).inputStream(), confirmed) })
        assertTrue(inbox.list().isEmpty())
    }

    @Test
    fun aRevokeDoesNotWaitForASlowShareAndTheShareIsRefused() {
        val confirmed = inbox.pairing
        val slow = object : InputStream() {
            private var read = false
            override fun read(): Int {
                if (read) return -1
                read = true
                endsMeanwhile { inbox.wipe() }
                return 1
            }
        }
        assertEquals(ShareRefusal.OTHER_COMPUTER, refusal { inbox.add("slow", slow, confirmed) })
        assertTrue(inbox.list().isEmpty())
        assertTrue(folder.listFiles().orEmpty().isEmpty())
    }

    @Test
    fun aShareThatWasCutOffLeavesNothingAfterARestart() {
        val whole = inbox.add("a", byteArrayOf(1).inputStream())
        File(folder, "f".repeat(32)).writeBytes(byteArrayOf(1, 2))
        val restarted = ShareInbox(folder) { nowMs }
        assertEquals(listOf(whole.id), restarted.list().map { it.id })
        assertEquals("the file and its description", 2, folder.listFiles().orEmpty().size)
    }

    @Test
    fun aPauseDoesNotWaitForTheDownloads() {
        val bytes = byteArrayOf(1, 2)
        duringSave = { endsMeanwhile { incoming.drop() } }
        incoming.begin(id, "n", 2, hash(bytes))
        assertEquals("n", incoming.append(id, 0, bytes) {}.savedAs)
        assertArrayEquals(bytes, saved["n"])
        assertTrue(staging.listFiles().orEmpty().isEmpty())
    }

    @Test
    fun anAbandonedTransferIsDeletedByItself() {
        incoming.begin(id, "n", 3, hash(byteArrayOf(1, 2, 3)))
        incoming.append(id, 0, byteArrayOf(1)) {}
        pass(IncomingFile.TIMEOUT_MS / 2)
        incoming.append(id, 1, byteArrayOf(2)) {}
        pass(IncomingFile.TIMEOUT_MS / 2 + 1)
        assertTrue("still in use", File(staging, "incoming").exists())
        pass(IncomingFile.TIMEOUT_MS / 2 + 1)
        assertFalse(File(staging, "incoming").exists())
    }

    private val id = "0".repeat(31) + "1"

    @Test
    fun aFileArrivesInPartsAndIsSavedOnce() {
        val bytes = "hello phone".toByteArray()
        incoming.begin(id, "../note.txt", bytes.size.toLong(), hash(bytes))
        assertNull(incoming.append(id, 0, bytes.copyOfRange(0, 5)) {}.savedAs)
        assertTrue(saved.isEmpty())
        assertEquals("note.txt", incoming.append(id, 5, bytes.copyOfRange(5, bytes.size)) {}.savedAs)
        assertArrayEquals(bytes, saved["note.txt"])
        assertFalse(File(staging, "incoming").exists())
        assertEquals(ErrorCode.FILE_NOT_FOUND, code { incoming.append(id, 0, bytes) {} })
    }

    @Test
    fun aBrokenTransferNeverReachesTheDownloads() {
        val bytes = byteArrayOf(1, 2, 3)
        fun begin() = incoming.begin(id, "n", 3, hash(bytes))
        begin()
        assertEquals("wrong bytes", ErrorCode.FILE_REJECTED, code { incoming.append(id, 0, byteArrayOf(9, 9, 9)) {} })
        begin()
        assertEquals("a gap", ErrorCode.FILE_REJECTED, code { incoming.append(id, 1, byteArrayOf(2)) {} })
        begin()
        assertEquals("too much", ErrorCode.FILE_REJECTED, code { incoming.append(id, 0, ByteArray(4)) {} })
        begin()
        incoming.append(id, 0, byteArrayOf(1)) {}
        nowMs += IncomingFile.TIMEOUT_MS + 1
        assertEquals("too late", ErrorCode.FILE_NOT_FOUND, code { incoming.append(id, 1, byteArrayOf(2, 3)) {} })
        begin()
        incoming.append(id, 0, byteArrayOf(1)) {}
        incoming.drop()
        assertEquals("dropped by a pause", ErrorCode.FILE_NOT_FOUND, code { incoming.append(id, 1, byteArrayOf(2, 3)) {} })
        begin()
        val paused = runCatching { incoming.append(id, 0, bytes) { throw BridgeException(ErrorCode.PAUSED, "p") } }.exceptionOrNull()
        assertEquals("a pause right before the save", ErrorCode.PAUSED, (paused as BridgeException).code)
        assertEquals(ErrorCode.FILE_REJECTED, code { incoming.begin(id, "n", ShareInbox.MAX_FILE_BYTES + 1, hash(bytes)) })
        assertTrue(saved.isEmpty())
        assertFalse(File(staging, "incoming").exists())
    }

    @Test
    fun onlyContentOfOtherAppsIsAccepted() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val content = SharedContent(context)
        assertTrue(content.isForeign(Uri.parse("content://com.example.photos/1")))
        val own = context.packageName
        for (address in listOf("file:///data/data/$own/files/x", "content://$own.provider/x", "content://0@$own.provider/x", "https://example.com/x")) {
            assertFalse(address, content.isForeign(Uri.parse(address)))
        }
        val many = ArrayList((1..50).map { Uri.parse("content://com.example.photos/$it") })
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, many)
        assertEquals(SharedContent.MAX_AT_ONCE, content.offered(intent).size)
        assertTrue(content.offered(Intent(Intent.ACTION_VIEW, many[0])).isEmpty())
    }
}
