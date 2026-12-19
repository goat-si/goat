package si.goat.mobile.features.richcontent.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.util.zip.CRC32
import java.util.zip.Deflater
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Red-first hostile-input tests for G3 ZIP hardening:
 * 1. P0: directory entries carrying compressed/uncompressed payloads must not bypass bounds via closeEntry().
 * 2. P1: EOCD + central directory validation and local-vs-central-directory consistency.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZipHostileInputTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    // ---- Finding 1 (P0): Hostile directory entry payloads ----

    @Test
    fun readBoundedZipArchive_rejectsDirectoryEntryCarryingLargeCompressedPayload() {
        // 512 KiB of zeroes inside a directory entry compresses to < 1 KiB.
        // Previously skipped counted reads and drained unboundedly in ZipInputStream.closeEntry().
        val bomb = ByteArray(512 * 1024)
        val zipBytes = buildZip("dir/" to bomb, compressionLevel = Deflater.BEST_COMPRESSION)
        assertTrue("Compressed payload should be tiny", zipBytes.size < 2048)

        val result = readBoundedZipArchive(zipBytes)
        assertTrue(
            "Directory entry carrying large compressed payload must be rejected as Corrupt, got $result",
            result is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_rejectsDirectoryEntryCarryingSmallPayload() {
        val zipBytes = buildZip("dir/" to "hidden-data".toByteArray())

        val result = readBoundedZipArchive(zipBytes)
        assertTrue(
            "Directory entry carrying any payload must be rejected as Corrupt, got $result",
            result is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_rejectsDirectoryPayloadEvenWhenCentralDirectoryForgesZeroSize() {
        // Forge the central directory uncompressedSize to 0 so the CD pre-check cannot rely on header size alone;
        // the local streaming loop itself must count and reject the directory payload without calling closeEntry().
        val bomb = ByteArray(256 * 1024)
        val zipBytes = buildZip("dir/" to bomb, compressionLevel = Deflater.BEST_COMPRESSION).copyOf()
        val cdOffset = findLastSignature(zipBytes, 0x02014b50L)
        assertTrue("CD entry must exist", cdOffset >= 0)
        putUInt32LE(zipBytes, cdOffset + 24, 0L)

        val result = readBoundedZipArchive(zipBytes)
        assertTrue(
            "Forged-CD directory payload must still be rejected by local bounded reads, got $result",
            result is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_acceptsValidEmptyDirectoryEntriesDeflatedAndStored() {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            // DEFLATED empty directory (writes 2-byte empty deflate stream, 0 uncompressed bytes).
            zos.putNextEntry(ZipEntry("deflated_dir/"))
            zos.closeEntry()

            // STORED empty directory (0 compressed, 0 uncompressed).
            val storedDir = ZipEntry("stored_dir/").apply {
                method = ZipEntry.STORED
                size = 0L
                compressedSize = 0L
                crc = 0L
            }
            zos.putNextEntry(storedDir)
            zos.closeEntry()

            zos.putNextEntry(ZipEntry("deflated_dir/hello.txt"))
            zos.write("hello".toByteArray())
            zos.closeEntry()
        }

        val result = readBoundedZipArchive(out.toByteArray())
        assertTrue("Valid archive with empty directories must be Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(1, archive.fileCount)
        assertEquals(3, archive.entries.size)
        assertTrue(archive.entries[0].isDirectory)
        assertTrue(archive.entries[1].isDirectory)
        assertEquals("hello", archive.entries[2].bytes.toString(StandardCharsets.UTF_8))
    }

    // ---- Finding 2 (P1): EOCD, central directory, and local-vs-CD consistency ----

    @Test
    fun readBoundedZipArchive_rejectsTruncatedArchiveAfterValidLocalEntry() {
        val full = buildZip("ok.txt" to "hello world".toByteArray())
        val cdOffset = findLastSignature(full, 0x02014b50L)
        assertTrue("CD offset must be found", cdOffset > 0)

        // Truncate right before central directory (local entry itself is completely valid).
        val truncatedNoCd = full.copyOf(cdOffset)
        val resNoCd = readBoundedZipArchive(truncatedNoCd)
        assertTrue("Archive truncated before CD must be Corrupt, got $resNoCd", resNoCd is ZipReadResult.Corrupt)

        // Truncate mid-EOCD (drop last 5 bytes).
        val truncatedMidEocd = full.copyOf(full.size - 5)
        val resMidEocd = readBoundedZipArchive(truncatedMidEocd)
        assertTrue("Archive truncated mid-EOCD must be Corrupt, got $resMidEocd", resMidEocd is ZipReadResult.Corrupt)
    }

    @Test
    fun readBoundedZipArchive_rejectsForgedEocdEntryCounts() {
        val valid = buildZip("a.txt" to "alpha".toByteArray())
        val eocdOffset = findLastSignature(valid, 0x06054b50L)
        assertTrue(eocdOffset > 0)

        // Forged higher count (2 instead of 1).
        val higherCount = valid.copyOf()
        putUInt16LE(higherCount, eocdOffset + 8, 2)
        putUInt16LE(higherCount, eocdOffset + 10, 2)
        assertTrue(readBoundedZipArchive(higherCount) is ZipReadResult.Corrupt)

        // Forged zero count (0 instead of 1).
        val zeroCount = valid.copyOf()
        putUInt16LE(zeroCount, eocdOffset + 8, 0)
        putUInt16LE(zeroCount, eocdOffset + 10, 0)
        assertTrue(readBoundedZipArchive(zeroCount) is ZipReadResult.Corrupt)

        // Mismatched entriesOnDisk vs totalEntries.
        val diskMismatch = valid.copyOf()
        putUInt16LE(diskMismatch, eocdOffset + 8, 1)
        putUInt16LE(diskMismatch, eocdOffset + 10, 2)
        assertTrue(readBoundedZipArchive(diskMismatch) is ZipReadResult.Corrupt)
    }

    @Test
    fun readBoundedZipArchive_rejectsMismatchedNameBetweenLocalHeaderAndCentralDirectory() {
        val zipBytes = buildZip("local.txt" to "payload".toByteArray()).copyOf()
        val cdOffset = findLastSignature(zipBytes, 0x02014b50L)
        assertTrue(cdOffset > 0)

        // Replace CD entry name "local.txt" with "other.txt" (exact same byte length).
        val replacement = "other.txt".toByteArray(StandardCharsets.UTF_8)
        System.arraycopy(replacement, 0, zipBytes, cdOffset + 46, replacement.size)

        val result = readBoundedZipArchive(zipBytes)
        assertTrue(
            "Local-vs-CD name mismatch must be Corrupt, got $result",
            result is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_rejectsOutOfRangeEocdAndLocalHeaderOffsets() {
        val valid = buildZip("a.txt" to "alpha".toByteArray())
        val cdOffset = findLastSignature(valid, 0x02014b50L)
        val eocdOffset = findLastSignature(valid, 0x06054b50L)
        assertTrue(cdOffset > 0 && eocdOffset > cdOffset)

        // 1. EOCD directoryOffset beyond archive size.
        val badEocdOffsetHigh = valid.copyOf()
        putUInt32LE(badEocdOffsetHigh, eocdOffset + 16, (valid.size + 100).toLong())
        assertTrue(readBoundedZipArchive(badEocdOffsetHigh) is ZipReadResult.Corrupt)

        // 2. EOCD directoryOffset shifted earlier so directoryOffset + directorySize != directoryEnd.
        val badEocdOffsetLow = valid.copyOf()
        putUInt32LE(badEocdOffsetLow, eocdOffset + 16, 0L)
        assertTrue(readBoundedZipArchive(badEocdOffsetLow) is ZipReadResult.Corrupt)

        // 3. CD entry relativeOffsetOfLocalHeader pointing past directoryOffset.
        val badLocalOffsetHigh = valid.copyOf()
        putUInt32LE(badLocalOffsetHigh, cdOffset + 42, (cdOffset + 10).toLong())
        assertTrue(readBoundedZipArchive(badLocalOffsetHigh) is ZipReadResult.Corrupt)

        // 4. CD entry relativeOffsetOfLocalHeader pointing to non-LFH bytes inside local area.
        val badLocalOffsetMid = valid.copyOf()
        putUInt32LE(badLocalOffsetMid, cdOffset + 42, 4L)
        assertTrue(readBoundedZipArchive(badLocalOffsetMid) is ZipReadResult.Corrupt)
    }

    @Test
    fun readBoundedZipArchive_rejectsCentralDirectoryOnlyAndLocalOnlyEntries() {
        // Central-directory-only entry: duplicate the CD entry with a different name pointing to same offset 0.
        val base = buildZip("real.txt" to "hello".toByteArray())
        val cdOffset = findLastSignature(base, 0x02014b50L)
        val eocdOffset = findLastSignature(base, 0x06054b50L)
        val cdEntry = base.copyOfRange(cdOffset, eocdOffset)
        val ghostCdEntry = cdEntry.copyOf()
        val ghostName = "fake.txt".toByteArray(StandardCharsets.UTF_8)
        System.arraycopy(ghostName, 0, ghostCdEntry, 46, ghostName.size)

        val cdOnlyOut = ByteArrayOutputStream()
        cdOnlyOut.write(base, 0, cdOffset)
        cdOnlyOut.write(cdEntry)
        cdOnlyOut.write(ghostCdEntry)
        val newCdSize = cdEntry.size * 2
        cdOnlyOut.write(makeEocd(count = 2, cdSize = newCdSize, cdOffset = cdOffset))
        assertTrue(readBoundedZipArchive(cdOnlyOut.toByteArray()) is ZipReadResult.Corrupt)

        // Local-only entry: two local entries in stream, but CD + EOCD only list the first one.
        val twoEntries = buildZip("one.txt" to "1".toByteArray(), "two.txt" to "2".toByteArray())
        val twoCdOffset = findLastSignature(twoEntries, 0x02014b50L)
        val firstCdOffset = findFirstSignature(twoEntries, 0x02014b50L)
        assertTrue(firstCdOffset in 1 until twoCdOffset)
        val onlyFirstCd = twoEntries.copyOfRange(firstCdOffset, twoCdOffset)
        val localOnlyOut = ByteArrayOutputStream()
        localOnlyOut.write(twoEntries, 0, firstCdOffset)
        localOnlyOut.write(onlyFirstCd)
        localOnlyOut.write(makeEocd(count = 1, cdSize = onlyFirstCd.size, cdOffset = firstCdOffset))
        assertTrue(readBoundedZipArchive(localOnlyOut.toByteArray()) is ZipReadResult.Corrupt)
    }

    @Test
    fun readBoundedZipArchive_acceptsCommentPaddedEocdAndRejectsTrailingGarbageOrSmuggledSignature() {
        // Legitimate comment-padded EOCD (4096 bytes comment).
        val comment = "C".repeat(4096)
        val commented = buildZip("notes.txt" to "with comment".toByteArray(), comment = comment)
        val result = readBoundedZipArchive(commented)
        assertTrue("Comment-padded EOCD must be Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(1, archive.fileCount)
        assertEquals("with comment", archive.entries.single().bytes.toString(StandardCharsets.UTF_8))

        // Trailing garbage after EOCD not covered by commentLength -> Corrupt.
        val withTrailingGarbage = commented + byteArrayOf(0x01, 0x02, 0x03, 0x04)
        assertTrue(readBoundedZipArchive(withTrailingGarbage) is ZipReadResult.Corrupt)

        // Fake EOCD signature smuggled inside archive comment -> Corrupt (matches RN zipDirectory.ts:132).
        val smuggledComment = "prefix" + "PK\u0005\u0006" + "x".repeat(30)
        val smuggled = buildZip("notes.txt" to "hi".toByteArray(), comment = smuggledComment)
        assertTrue(readBoundedZipArchive(smuggled) is ZipReadResult.Corrupt)
    }

    @Test
    fun readBoundedZipArchive_handlesZip64AndRejectsUnsupportedOrHostileZip64AndMetadataTricks() {
        // Valid single-disk ZIP64 archive (matching RN zipDirectory.ts rules).
        val validZip64 = buildStoredZip64Archive("hello.txt", "zip64-ok".toByteArray())
        val zip64Result = readBoundedZipArchive(validZip64)
        assertTrue("Valid single-disk ZIP64 must be Ready, got $zip64Result", zip64Result is ZipReadResult.Ready)
        assertEquals(
            "zip64-ok",
            (zip64Result as ZipReadResult.Ready).archive.entries.single().bytes.toString(StandardCharsets.UTF_8),
        )

        // Malformed ZIP64: corrupt locator total-disks field (2 instead of 1).
        val badZip64 = validZip64.copyOf()
        val locatorOffset = findLastSignature(badZip64, 0x07064b50L)
        assertTrue(locatorOffset > 0)
        putUInt32LE(badZip64, locatorOffset + 16, 2L)
        assertTrue(readBoundedZipArchive(badZip64) is ZipReadResult.Corrupt)

        // Symlink Unix mode in central directory externalAttributes (0o120777 << 16).
        val symlinkZip = buildZip("link.txt" to "target".toByteArray()).copyOf()
        val symCd = findLastSignature(symlinkZip, 0x02014b50L)
        putUInt32LE(symlinkZip, symCd + 38, (0xA1FFL shl 16))
        assertTrue(readBoundedZipArchive(symlinkZip) is ZipReadResult.Corrupt)

        // Valid empty 22-byte ZIP archive stays Ready.
        val emptyZip = makeEocd(count = 0, cdSize = 0, cdOffset = 0)
        val emptyResult = readBoundedZipArchive(emptyZip)
        assertTrue("Valid empty ZIP must be Ready, got $emptyResult", emptyResult is ZipReadResult.Ready)
        assertEquals(0, (emptyResult as ZipReadResult.Ready).archive.fileCount)
    }

    @Test
    fun readBoundedZipArchive_validMultiEntryArchiveStillReady() {
        val zipBytes = buildZip(
            "docs/readme.md" to "# Hello".toByteArray(),
            "src/app.kt" to "fun main() = Unit".toByteArray(),
        )
        val result = readBoundedZipArchive(zipBytes)
        assertTrue("Valid archive must stay Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(2, archive.fileCount)
        assertEquals(listOf("docs/readme.md", "src/app.kt"), archive.entries.map { it.path })
    }

    @Test
    fun checkZipDirectory_blocksUnicodePathZipSlipZip64ExtraBombStoreMismatchAndZeroCompressed() {
        // Info-ZIP 0x7075 Unicode Path zip-slip smuggling.
        val unicodeZipSlip = buildStoredSingleEntryWithCdExtra(
            name = "benign.txt",
            data = "ok".toByteArray(),
            cdExtra = makeUnicodePathExtra("../../etc/passwd"),
        )
        val uniRes = checkZipDirectory(unicodeZipSlip)
        assertTrue("0x7075 zip-slip must be Corrupt, got $uniRes", uniRes is ZipDirectoryCheckResult.Corrupt)
        assertTrue(readBoundedZipArchive(unicodeZipSlip) is ZipReadResult.Corrupt)

        // ZIP64 0x0001 extra field declaring a 100 MiB bomb.
        val zip64Bomb = buildStoredSingleEntryWithCdExtra(
            name = "huge.txt",
            data = "tiny".toByteArray(),
            cdExtra = makeZip64Extra(uncompressed = 100L * 1024L * 1024L, compressed = 4L),
            overrideCdCompressed = 0xFFFFFFFFL,
            overrideCdUncompressed = 0xFFFFFFFFL,
        )
        val z64BombRes = checkZipDirectory(zip64Bomb)
        assertTrue("ZIP64 extra size bomb must be Corrupt, got $z64BombRes", z64BombRes is ZipDirectoryCheckResult.Corrupt)

        // STORE entry with mismatched compressed vs uncompressed size.
        val storeMismatch = buildStoredSingleEntryWithCdExtra(
            name = "a.txt",
            data = "1234567890".toByteArray(),
            cdExtra = ByteArray(0),
            overrideCdUncompressed = 20L,
        )
        assertTrue(checkZipDirectory(storeMismatch) is ZipDirectoryCheckResult.Corrupt)

        // Zero compressed size with positive uncompressed size.
        val zeroCompressed = buildZip("a.txt" to "hello".toByteArray()).copyOf()
        val cdOff = findLastSignature(zeroCompressed, 0x02014b50L)
        putUInt32LE(zeroCompressed, cdOff + 20, 0L)
        assertTrue(checkZipDirectory(zeroCompressed) is ZipDirectoryCheckResult.Corrupt)

        // Pure helper parity checks.
        assertTrue(isZipUnixSymlinkOrSpecial(0xA1FFL shl 16))
        assertTrue(!isZipUnixSymlinkOrSpecial(0x81A4L shl 16))
        assertTrue(!isZipRatioBomb(compressedBytes = 10L, uncompressedBytes = 4096L))
        assertTrue(isZipRatioBomb(compressedBytes = 100L, uncompressedBytes = 100L * 1024L))
    }

    private fun buildStoredSingleEntryWithCdExtra(
        name: String,
        data: ByteArray,
        cdExtra: ByteArray,
        overrideCdCompressed: Long? = null,
        overrideCdUncompressed: Long? = null,
    ): ByteArray {
        val nameBytes = name.toByteArray(StandardCharsets.UTF_8)
        val crc = CRC32().apply { update(data) }.value
        val out = ByteArrayOutputStream()

        val lfh = ByteArray(30 + nameBytes.size)
        putUInt32LE(lfh, 0, 0x04034b50L)
        putUInt16LE(lfh, 4, 20)
        putUInt16LE(lfh, 8, 0)
        putUInt32LE(lfh, 14, crc)
        putUInt32LE(lfh, 18, data.size.toLong())
        putUInt32LE(lfh, 22, data.size.toLong())
        putUInt16LE(lfh, 26, nameBytes.size)
        System.arraycopy(nameBytes, 0, lfh, 30, nameBytes.size)
        out.write(lfh)
        out.write(data)

        val cdOffset = out.size()
        val cd = ByteArray(46 + nameBytes.size + cdExtra.size)
        putUInt32LE(cd, 0, 0x02014b50L)
        putUInt16LE(cd, 4, 20)
        putUInt16LE(cd, 6, 20)
        putUInt16LE(cd, 10, 0)
        putUInt32LE(cd, 16, crc)
        putUInt32LE(cd, 20, overrideCdCompressed ?: data.size.toLong())
        putUInt32LE(cd, 24, overrideCdUncompressed ?: data.size.toLong())
        putUInt16LE(cd, 28, nameBytes.size)
        putUInt16LE(cd, 30, cdExtra.size)
        putUInt32LE(cd, 42, 0L)
        System.arraycopy(nameBytes, 0, cd, 46, nameBytes.size)
        System.arraycopy(cdExtra, 0, cd, 46 + nameBytes.size, cdExtra.size)
        out.write(cd)
        out.write(makeEocd(count = 1, cdSize = cd.size, cdOffset = cdOffset))
        return out.toByteArray()
    }

    private fun makeUnicodePathExtra(unicodePath: String): ByteArray {
        val pathBytes = unicodePath.toByteArray(StandardCharsets.UTF_8)
        val out = ByteArray(4 + 5 + pathBytes.size)
        putUInt16LE(out, 0, 0x7075)
        putUInt16LE(out, 2, 5 + pathBytes.size)
        out[4] = 1
        putUInt32LE(out, 5, 0x12345678L)
        System.arraycopy(pathBytes, 0, out, 9, pathBytes.size)
        return out
    }

    private fun makeZip64Extra(uncompressed: Long, compressed: Long): ByteArray {
        val out = ByteArray(4 + 16)
        putUInt16LE(out, 0, 0x0001)
        putUInt16LE(out, 2, 16)
        putInt64LE(out, 4, uncompressed)
        putInt64LE(out, 12, compressed)
        return out
    }

    private fun buildZip(
        vararg entries: Pair<String, ByteArray>,
        compressionLevel: Int = Deflater.DEFAULT_COMPRESSION,
        comment: String? = null,
    ): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            zos.setLevel(compressionLevel)
            if (comment != null) zos.setComment(comment)
            for ((name, bytes) in entries) {
                zos.putNextEntry(ZipEntry(name))
                zos.write(bytes)
                zos.closeEntry()
            }
        }
        return out.toByteArray()
    }

    private fun buildStoredZip64Archive(name: String, data: ByteArray): ByteArray {
        val nameBytes = name.toByteArray(StandardCharsets.UTF_8)
        val crc = CRC32().apply { update(data) }.value
        val out = ByteArrayOutputStream()

        // Local file header (STORED, method = 0).
        val lfh = ByteArray(30 + nameBytes.size)
        putUInt32LE(lfh, 0, 0x04034b50L)
        putUInt16LE(lfh, 4, 45)
        putUInt16LE(lfh, 8, 0)
        putUInt32LE(lfh, 14, crc)
        putUInt32LE(lfh, 18, data.size.toLong())
        putUInt32LE(lfh, 22, data.size.toLong())
        putUInt16LE(lfh, 26, nameBytes.size)
        System.arraycopy(nameBytes, 0, lfh, 30, nameBytes.size)
        out.write(lfh)
        out.write(data)

        val cdOffset = out.size()
        val cd = ByteArray(46 + nameBytes.size)
        putUInt32LE(cd, 0, 0x02014b50L)
        putUInt16LE(cd, 4, 45)
        putUInt16LE(cd, 6, 45)
        putUInt16LE(cd, 10, 0)
        putUInt32LE(cd, 16, crc)
        putUInt32LE(cd, 20, data.size.toLong())
        putUInt32LE(cd, 24, data.size.toLong())
        putUInt16LE(cd, 28, nameBytes.size)
        putUInt32LE(cd, 42, 0L)
        System.arraycopy(nameBytes, 0, cd, 46, nameBytes.size)
        out.write(cd)
        val cdSize = cd.size

        // ZIP64 EOCD record (56 bytes).
        val zip64RecordOffset = out.size().toLong()
        val z64 = ByteArray(56)
        putUInt32LE(z64, 0, 0x06064b50L)
        putInt64LE(z64, 4, 44L)
        putUInt16LE(z64, 12, 45)
        putUInt16LE(z64, 14, 45)
        putUInt32LE(z64, 16, 0L)
        putUInt32LE(z64, 20, 0L)
        putInt64LE(z64, 24, 1L)
        putInt64LE(z64, 32, 1L)
        putInt64LE(z64, 40, cdSize.toLong())
        putInt64LE(z64, 48, cdOffset.toLong())
        out.write(z64)

        // ZIP64 EOCD locator (20 bytes).
        val loc = ByteArray(20)
        putUInt32LE(loc, 0, 0x07064b50L)
        putUInt32LE(loc, 4, 0L)
        putInt64LE(loc, 8, zip64RecordOffset)
        putUInt32LE(loc, 16, 1L)
        out.write(loc)

        // Standard EOCD (22 bytes) with ZIP64 sentinels.
        val eocd = ByteArray(22)
        putUInt32LE(eocd, 0, 0x06054b50L)
        putUInt16LE(eocd, 8, 0xFFFF)
        putUInt16LE(eocd, 10, 0xFFFF)
        putUInt32LE(eocd, 12, 0xFFFFFFFFL)
        putUInt32LE(eocd, 16, 0xFFFFFFFFL)
        out.write(eocd)

        return out.toByteArray()
    }

    private fun makeEocd(count: Int, cdSize: Int, cdOffset: Int): ByteArray {
        val eocd = ByteArray(22)
        putUInt32LE(eocd, 0, 0x06054b50L)
        putUInt16LE(eocd, 8, count)
        putUInt16LE(eocd, 10, count)
        putUInt32LE(eocd, 12, cdSize.toLong())
        putUInt32LE(eocd, 16, cdOffset.toLong())
        return eocd
    }

    private fun findFirstSignature(bytes: ByteArray, signature: Long): Int {
        for (i in 0..bytes.size - 4) {
            if (readUInt32(bytes, i) == signature) return i
        }
        return -1
    }

    private fun findLastSignature(bytes: ByteArray, signature: Long): Int {
        for (i in bytes.size - 4 downTo 0) {
            if (readUInt32(bytes, i) == signature) return i
        }
        return -1
    }

    private fun readUInt32(bytes: ByteArray, offset: Int): Long =
        (bytes[offset].toLong() and 0xFFL) or
            ((bytes[offset + 1].toLong() and 0xFFL) shl 8) or
            ((bytes[offset + 2].toLong() and 0xFFL) shl 16) or
            ((bytes[offset + 3].toLong() and 0xFFL) shl 24)

    private fun putUInt16LE(bytes: ByteArray, offset: Int, value: Int) {
        bytes[offset] = (value and 0xFF).toByte()
        bytes[offset + 1] = ((value ushr 8) and 0xFF).toByte()
    }

    private fun putUInt32LE(bytes: ByteArray, offset: Int, value: Long) {
        bytes[offset] = (value and 0xFFL).toByte()
        bytes[offset + 1] = ((value ushr 8) and 0xFFL).toByte()
        bytes[offset + 2] = ((value ushr 16) and 0xFFL).toByte()
        bytes[offset + 3] = ((value ushr 24) and 0xFFL).toByte()
    }

    private fun putInt64LE(bytes: ByteArray, offset: Int, value: Long) {
        for (i in 0 until 8) {
            bytes[offset + i] = ((value ushr (i * 8)) and 0xFFL).toByte()
        }
    }
}
