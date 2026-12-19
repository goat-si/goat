package si.goat.mobile.features.richcontent.media

import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.util.zip.CRC32
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** A ZIP64 local header offset near Long.MAX_VALUE is corrupt, never an overflow crash (review round 11). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZipOffsetOverflowTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private fun put16(b: ByteArray, o: Int, v: Int) { b[o] = v.toByte(); b[o + 1] = (v ushr 8).toByte() }
    private fun put32(b: ByteArray, o: Int, v: Long) { for (i in 0 until 4) b[o + i] = (v ushr (8 * i)).toByte() }
    private fun put64(b: ByteArray, o: Int, v: Long) { for (i in 0 until 8) b[o + i] = (v ushr (8 * i)).toByte() }

    private fun archiveWithLocalHeaderOffset(offset64: Long): ByteArray {
        val name = "a.txt".toByteArray(StandardCharsets.UTF_8)
        val data = "hi".toByteArray()
        val crc = CRC32().apply { update(data) }.value
        val out = ByteArrayOutputStream()
        val lfh = ByteArray(30 + name.size)
        put32(lfh, 0, 0x04034b50L); put16(lfh, 4, 20); put32(lfh, 14, crc)
        put32(lfh, 18, data.size.toLong()); put32(lfh, 22, data.size.toLong()); put16(lfh, 26, name.size)
        System.arraycopy(name, 0, lfh, 30, name.size)
        out.write(lfh); out.write(data)
        val cdOffset = out.size()
        val extra = ByteArray(12)
        put16(extra, 0, 0x0001); put16(extra, 2, 8); put64(extra, 4, offset64)
        val cd = ByteArray(46 + name.size + extra.size)
        put32(cd, 0, 0x02014b50L); put16(cd, 4, 45); put16(cd, 6, 45); put32(cd, 16, crc)
        put32(cd, 20, data.size.toLong()); put32(cd, 24, data.size.toLong())
        put16(cd, 28, name.size); put16(cd, 30, extra.size); put32(cd, 42, 0xFFFFFFFFL)
        System.arraycopy(name, 0, cd, 46, name.size)
        System.arraycopy(extra, 0, cd, 46 + name.size, extra.size)
        out.write(cd)
        val eocd = ByteArray(22)
        put32(eocd, 0, 0x06054b50L); put16(eocd, 8, 1); put16(eocd, 10, 1)
        put32(eocd, 12, cd.size.toLong()); put32(eocd, 16, cdOffset.toLong())
        out.write(eocd)
        return out.toByteArray()
    }

    @Test
    fun aMaximalZip64LocalHeaderOffsetIsCorruptWithoutAnException() {
        for (offset in listOf(Long.MAX_VALUE, Long.MAX_VALUE - 29, Int.MAX_VALUE.toLong() + 1)) {
            val bytes = archiveWithLocalHeaderOffset(offset)
            assertTrue("checkZipDirectory offset=$offset", checkZipDirectory(bytes) is ZipDirectoryCheckResult.Corrupt)
            assertTrue("readBoundedZipArchive offset=$offset", readBoundedZipArchive(bytes) is ZipReadResult.Corrupt)
        }
    }

    @Test
    fun theSameArchiveWithARealOffsetIsReady() {
        assertTrue(readBoundedZipArchive(archiveWithLocalHeaderOffset(0L)) is ZipReadResult.Ready)
    }
}
