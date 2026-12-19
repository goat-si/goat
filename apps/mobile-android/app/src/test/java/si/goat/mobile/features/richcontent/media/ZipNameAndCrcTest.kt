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
 * Red-first end-to-end tests for G5 ZIP name decoding and CRC-32 verification:
 * 1. P1: Per-entry name decoding (CP437 without EFS bit 11, UTF-8 with bit 11, mixed archives)
 *        without failing in single-charset ZipInputStream.
 * 2. P1: Central CRC-32, local/data-descriptor CRC-32, and computed inflated-byte CRC-32
 *        must all match; forged central or local CRC is Corrupt while data-descriptor archives stay Ready.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZipNameAndCrcTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    // ---- Finding 1 (P1): Per-entry CP437 / UTF-8 name decoding ----

    @Test
    fun readBoundedZipArchive_acceptsCp437NamedEntryStoredAndDeflated() {
        // CP437: 0x82 = 'é', 0x8A = 'è', EFS bit 11 = 0.
        val cafeAcuteName = ascii("caf") + byteArrayOf(0x82.toByte()) + ascii(".txt")
        val cafeGraveName = ascii("dossier/caf") + byteArrayOf(0x8A.toByte()) + ascii(".txt")
        val zipBytes = buildRawZip(
            RawZipSpec(
                rawName = cafeAcuteName,
                data = "cp437 deflated body".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = 0,
            ),
            RawZipSpec(
                rawName = cafeGraveName,
                data = "cp437 stored body".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = 0,
            ),
        )

        val result = readBoundedZipArchive(zipBytes)
        assertTrue("CP437-named archive must be Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(2, archive.fileCount)
        assertEquals(listOf("café.txt", "dossier/cafè.txt"), archive.entries.map { it.path })
        assertEquals(listOf("café.txt", "cafè.txt"), archive.entries.map { it.name })
        assertEquals("cp437 deflated body", archive.entries[0].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("cp437 stored body", archive.entries[1].bytes.toString(StandardCharsets.UTF_8))
    }

    @Test
    fun readBoundedZipArchive_acceptsUtf8FlaggedEntryAndRejectsInvalidUtf8WhenFlagged() {
        val zipBytes = buildRawZip(
            RawZipSpec(
                rawName = "notes/café-한글.txt".toByteArray(StandardCharsets.UTF_8),
                data = "utf8 deflated".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = FLAG_UTF8,
            ),
            RawZipSpec(
                rawName = "docs/日本語.md".toByteArray(StandardCharsets.UTF_8),
                data = "# こんにちは".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = FLAG_UTF8,
            ),
        )

        val result = readBoundedZipArchive(zipBytes)
        assertTrue("UTF-8-flagged archive must be Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(2, archive.fileCount)
        assertEquals(listOf("notes/café-한글.txt", "docs/日本語.md"), archive.entries.map { it.path })
        assertEquals("utf8 deflated", archive.entries[0].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("# こんにちは", archive.entries[1].bytes.toString(StandardCharsets.UTF_8))

        // Bit 11 set with non-UTF-8 CP437 byte 0x82 must be rejected as Corrupt by checkZipDirectory and reader.
        val badFlagged = buildRawZip(
            RawZipSpec(
                rawName = ascii("caf") + byteArrayOf(0x82.toByte()) + ascii(".txt"),
                data = "bad".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = FLAG_UTF8,
            ),
        )
        assertTrue(
            "Invalid UTF-8 with EFS bit 11 set must fail checkZipDirectory",
            checkZipDirectory(badFlagged) is ZipDirectoryCheckResult.Corrupt,
        )
        assertTrue(
            "Invalid UTF-8 with EFS bit 11 set must be Corrupt",
            readBoundedZipArchive(badFlagged) is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_acceptsMixedCp437AndUtf8Archive() {
        val cp437Acute = ascii("caf") + byteArrayOf(0x82.toByte()) + ascii(".txt")
        val cp437Grave = ascii("caf") + byteArrayOf(0x8A.toByte()) + ascii(".txt")
        val cp437Dir = byteArrayOf(0x81.toByte()) + ascii("ber/") // 'ü' in CP437 is 0x81
        val unflaggedUtf8 = ascii("na") + byteArrayOf(0xC3.toByte(), 0xAF.toByte()) + ascii("ve.txt")
        val flaggedUtf8 = "한글/보고서.txt".toByteArray(StandardCharsets.UTF_8)

        val zipBytes = buildRawZip(
            RawZipSpec(
                rawName = cp437Acute,
                data = "CP437 e-acute".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = 0,
            ),
            RawZipSpec(
                rawName = cp437Grave,
                data = "CP437 e-grave".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = 0,
            ),
            RawZipSpec(
                rawName = flaggedUtf8,
                data = "UTF-8 flagged".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = FLAG_UTF8,
            ),
            RawZipSpec(
                rawName = unflaggedUtf8,
                data = "UTF-8 unflagged".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = 0,
            ),
            RawZipSpec(
                rawName = cp437Dir,
                data = ByteArray(0),
                method = METHOD_STORED,
                flags = 0,
            ),
        )

        val result = readBoundedZipArchive(zipBytes)
        assertTrue("Mixed CP437/UTF-8 archive must be Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(4, archive.fileCount)
        assertEquals(
            listOf("café.txt", "cafè.txt", "한글/보고서.txt", "naïve.txt", "über"),
            archive.entries.map { it.path },
        )
        assertEquals("CP437 e-acute", archive.entries[0].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("CP437 e-grave", archive.entries[1].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("UTF-8 flagged", archive.entries[2].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("UTF-8 unflagged", archive.entries[3].bytes.toString(StandardCharsets.UTF_8))
        assertTrue(archive.entries[4].isDirectory)
    }

    // ---- Finding 2 (P1): Central CRC, local CRC, computed CRC, and data descriptor ----

    @Test
    fun readBoundedZipArchive_rejectsForgedCentralCrcWithUntouchedLocalBytes() {
        // Case A: DEFLATED archive with data descriptor (from ZipOutputStream), only CD CRC forged.
        val deflated = buildZipOutputStreamArchive("hello.txt" to "hello world".toByteArray(StandardCharsets.UTF_8))
        val forgedDeflated = deflated.copyOf()
        val deflatedCdOffset = findLastSignature(forgedDeflated, 0x02014b50L)
        assertTrue(deflatedCdOffset > 0)
        putUInt32LE(forgedDeflated, deflatedCdOffset + 16, readUInt32LE(forgedDeflated, deflatedCdOffset + 16) xor 1L)

        val deflatedRes = readBoundedZipArchive(forgedDeflated)
        assertTrue(
            "Forged central CRC on DEFLATED archive must be Corrupt, got $deflatedRes",
            deflatedRes is ZipReadResult.Corrupt,
        )

        // Case B: STORED archive without bit 3, only CD CRC forged while local header & bytes untouched.
        val stored = buildRawZip(
            RawZipSpec(
                rawName = "stored.txt".toByteArray(StandardCharsets.UTF_8),
                data = "stored bytes".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = 0,
            ),
        )
        val forgedStored = stored.copyOf()
        val storedCdOffset = findLastSignature(forgedStored, 0x02014b50L)
        assertTrue(storedCdOffset > 0)
        putUInt32LE(forgedStored, storedCdOffset + 16, readUInt32LE(forgedStored, storedCdOffset + 16) xor 1L)

        val storedRes = readBoundedZipArchive(forgedStored)
        assertTrue(
            "Forged central CRC on STORED archive must be Corrupt, got $storedRes",
            storedRes is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_rejectsForgedLocalCrcAndForgedPayloadCrc() {
        // Case A: STORED archive (bit 3 = 0) with forged local header CRC, untouched CD CRC and payload.
        val stored = buildRawZip(
            RawZipSpec(
                rawName = "local-crc.txt".toByteArray(StandardCharsets.UTF_8),
                data = "integrity check".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = 0,
            ),
        )
        val forgedLocal = stored.copyOf()
        putUInt32LE(forgedLocal, 14, readUInt32LE(forgedLocal, 14) xor 0xFFL)
        assertTrue(
            "Forged local header CRC must fail checkZipDirectory",
            checkZipDirectory(forgedLocal) is ZipDirectoryCheckResult.Corrupt,
        )
        assertTrue(
            "Forged local header CRC must be Corrupt",
            readBoundedZipArchive(forgedLocal) is ZipReadResult.Corrupt,
        )

        // Case B: Forged BOTH local CRC and central CRC to the same wrong value while payload is untouched.
        val forgedBoth = stored.copyOf()
        val fakeCrc = readUInt32LE(forgedBoth, 14) xor 0x55AA55AAL
        putUInt32LE(forgedBoth, 14, fakeCrc)
        val cdOffset = findLastSignature(forgedBoth, 0x02014b50L)
        putUInt32LE(forgedBoth, cdOffset + 16, fakeCrc)
        assertTrue(
            "Matching forged local+central CRC disagreeing with computed bytes must be Corrupt",
            readBoundedZipArchive(forgedBoth) is ZipReadResult.Corrupt,
        )

        // Case C: DEFLATED archive with bit 3 set and forged data-descriptor CRC, untouched CD CRC and payload.
        val ddArchive = buildRawZip(
            RawZipSpec(
                rawName = "dd.txt".toByteArray(StandardCharsets.UTF_8),
                data = "descriptor payload".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = FLAG_DATA_DESCRIPTOR,
                dataDescriptor = DataDescriptorStyle.SIGNED_32,
            ),
        )
        val forgedDd = ddArchive.copyOf()
        val ddSigOffset = findLastSignature(forgedDd, 0x08074b50L)
        assertTrue("Signed data descriptor must be present", ddSigOffset > 0)
        putUInt32LE(forgedDd, ddSigOffset + 4, readUInt32LE(forgedDd, ddSigOffset + 4) xor 1L)
        assertTrue(
            "Forged data-descriptor CRC must be Corrupt",
            readBoundedZipArchive(forgedDd) is ZipReadResult.Corrupt,
        )

        // Case D: DEFLATED archive with bit 3 set and forged non-zero LFH CRC while descriptor & CD match.
        val forgedNonZeroLfh = ddArchive.copyOf()
        putUInt32LE(forgedNonZeroLfh, 14, 0xDEADBEEFL)
        assertTrue(
            "Forged non-zero LFH CRC on bit-3 archive must be Corrupt",
            readBoundedZipArchive(forgedNonZeroLfh) is ZipReadResult.Corrupt,
        )
    }

    @Test
    fun readBoundedZipArchive_acceptsDataDescriptorArchivesSignedAndUnsigned() {
        // 1. Standard ZipOutputStream DEFLATED archive (uses bit 3 + 16-byte PK\x07\x08 signed descriptor).
        val zosArchive = buildZipOutputStreamArchive(
            "dir/" to ByteArray(0),
            "dir/one.txt" to "first entry via ZipOutputStream".toByteArray(StandardCharsets.UTF_8),
            "dir/two.txt" to "second entry via ZipOutputStream".toByteArray(StandardCharsets.UTF_8),
        )
        val zosResult = readBoundedZipArchive(zosArchive)
        assertTrue("ZipOutputStream bit-3 archive must stay Ready, got $zosResult", zosResult is ZipReadResult.Ready)
        val zosData = (zosResult as ZipReadResult.Ready).archive
        assertEquals(2, zosData.fileCount)
        assertEquals("first entry via ZipOutputStream", zosData.entries[1].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("second entry via ZipOutputStream", zosData.entries[2].bytes.toString(StandardCharsets.UTF_8))

        // 2. Unsigned 12-byte data descriptor (APPNOTE 4.3.9.3 without PK\x07\x08 signature) + CP437 name.
        val unsignedDdArchive = buildRawZip(
            RawZipSpec(
                rawName = ascii("caf") + byteArrayOf(0x82.toByte()) + ascii(".txt"),
                data = "unsigned data descriptor body".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = FLAG_DATA_DESCRIPTOR,
                dataDescriptor = DataDescriptorStyle.UNSIGNED_32,
            ),
            RawZipSpec(
                rawName = "second.txt".toByteArray(StandardCharsets.UTF_8),
                data = "second body".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = FLAG_DATA_DESCRIPTOR,
                dataDescriptor = DataDescriptorStyle.SIGNED_32,
            ),
        )
        val unsignedRes = readBoundedZipArchive(unsignedDdArchive)
        assertTrue("Unsigned 12-byte data-descriptor archive must stay Ready, got $unsignedRes", unsignedRes is ZipReadResult.Ready)
        val unsignedData = (unsignedRes as ZipReadResult.Ready).archive
        assertEquals(listOf("café.txt", "second.txt"), unsignedData.entries.map { it.path })
        assertEquals("unsigned data descriptor body", unsignedData.entries[0].bytes.toString(StandardCharsets.UTF_8))
        assertEquals("second body", unsignedData.entries[1].bytes.toString(StandardCharsets.UTF_8))

        // 3. ZIP64 24-byte signed data descriptor stays Ready, and forging its CRC becomes Corrupt.
        val zip64DdArchive = buildRawZip(
            RawZipSpec(
                rawName = "zip64-dd.txt".toByteArray(StandardCharsets.UTF_8),
                data = "zip64 descriptor payload".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = FLAG_DATA_DESCRIPTOR,
                dataDescriptor = DataDescriptorStyle.SIGNED_64,
            ),
        )
        val zip64DdRes = readBoundedZipArchive(zip64DdArchive)
        assertTrue("ZIP64 24-byte data-descriptor archive must stay Ready, got $zip64DdRes", zip64DdRes is ZipReadResult.Ready)
        assertEquals(
            "zip64 descriptor payload",
            (zip64DdRes as ZipReadResult.Ready).archive.entries.single().bytes.toString(StandardCharsets.UTF_8),
        )
        val forgedZip64Dd = zip64DdArchive.copyOf()
        val z64DdSig = findLastSignature(forgedZip64Dd, 0x08074b50L)
        putUInt32LE(forgedZip64Dd, z64DdSig + 4, readUInt32LE(forgedZip64Dd, z64DdSig + 4) xor 1L)
        assertTrue("Forged ZIP64 data-descriptor CRC must be Corrupt", readBoundedZipArchive(forgedZip64Dd) is ZipReadResult.Corrupt)
    }

    @Test
    fun readBoundedZipArchive_enforcesDirectInflaterBoundsAndRejectsEncryptedOrUnsupportedMethod() {
        // Encrypted flag (bit 0) must be rejected cleanly as Corrupt.
        val encrypted = buildRawZip(
            RawZipSpec(
                rawName = "secret.txt".toByteArray(StandardCharsets.UTF_8),
                data = "ciphertext".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_STORED,
                flags = 0x0001,
            ),
        )
        assertTrue(
            "Encrypted entry must be Corrupt",
            readBoundedZipArchive(encrypted) is ZipReadResult.Corrupt,
        )

        // Unsupported compression method (e.g., 12 = BZIP2) must be rejected as Corrupt.
        val unsupportedMethod = buildRawZip(
            RawZipSpec(
                rawName = "bzip.txt".toByteArray(StandardCharsets.UTF_8),
                data = "payload".toByteArray(StandardCharsets.UTF_8),
                method = 12,
                flags = 0,
            ),
        )
        assertTrue(
            "Unsupported compression method must be Corrupt",
            readBoundedZipArchive(unsupportedMethod) is ZipReadResult.Corrupt,
        )

        // Trailing garbage byte inside compressedSize span after valid deflate stream -> Corrupt.
        val trailingGarbage = buildRawZip(
            RawZipSpec(
                rawName = "trail.txt".toByteArray(StandardCharsets.UTF_8),
                data = "clean text".toByteArray(StandardCharsets.UTF_8),
                method = METHOD_DEFLATED,
                flags = 0,
                appendCompressedGarbage = byteArrayOf(0x00, 0xFF.toByte()),
            ),
        )
        assertTrue(
            "Trailing bytes inside compressed span after deflate EOS must be Corrupt",
            readBoundedZipArchive(trailingGarbage) is ZipReadResult.Corrupt,
        )

        // Directory with deflated payload whose header sizes are forged to 0 -> bounded Inflater rejects.
        val bombBytes = ByteArray(128 * 1024)
        val compressedBomb = deflateRaw(bombBytes)
        val forgedDirBomb = buildRawZip(
            RawZipSpec(
                rawName = "dir/".toByteArray(StandardCharsets.UTF_8),
                data = bombBytes,
                method = METHOD_DEFLATED,
                flags = 0,
                overrideCompressedBytes = compressedBomb,
                overrideUncompressedSize = 0L,
                overrideCrc = 0L,
            ),
        )
        assertTrue(
            "Forged-zero-size deflated directory bomb must be rejected as Corrupt",
            readBoundedZipArchive(forgedDirBomb) is ZipReadResult.Corrupt,
        )
    }

    // ---- Test ZIP builders ----

    private enum class DataDescriptorStyle {
        NONE,
        SIGNED_32,
        UNSIGNED_32,
        SIGNED_64,
    }

    private data class RawZipSpec(
        val rawName: ByteArray,
        val data: ByteArray,
        val method: Int,
        val flags: Int,
        val dataDescriptor: DataDescriptorStyle = DataDescriptorStyle.NONE,
        val appendCompressedGarbage: ByteArray = ByteArray(0),
        val overrideCompressedBytes: ByteArray? = null,
        val overrideUncompressedSize: Long? = null,
        val overrideCrc: Long? = null,
    )

    private fun buildRawZip(vararg specs: RawZipSpec): ByteArray {
        val out = ByteArrayOutputStream()
        val cdRecords = ArrayList<ByteArray>(specs.size)

        for (spec in specs) {
            val lfhOffset = out.size().toLong()
            val crc = spec.overrideCrc ?: CRC32().apply { update(spec.data) }.value
            val basePayload = spec.overrideCompressedBytes ?: when (spec.method) {
                METHOD_DEFLATED -> deflateRaw(spec.data)
                else -> spec.data
            }
            val payload = if (spec.appendCompressedGarbage.isEmpty()) {
                basePayload
            } else {
                basePayload + spec.appendCompressedGarbage
            }
            val compSize = payload.size.toLong()
            val uncompSize = spec.overrideUncompressedSize ?: spec.data.size.toLong()
            val hasDd = (spec.flags and FLAG_DATA_DESCRIPTOR) != 0

            val lfh = ByteArray(30 + spec.rawName.size)
            putUInt32LE(lfh, 0, 0x04034b50L)
            putUInt16LE(lfh, 4, 20)
            putUInt16LE(lfh, 6, spec.flags)
            putUInt16LE(lfh, 8, spec.method)
            putUInt32LE(lfh, 14, if (hasDd) 0L else crc)
            putUInt32LE(lfh, 18, if (hasDd) 0L else compSize)
            putUInt32LE(lfh, 22, if (hasDd) 0L else uncompSize)
            putUInt16LE(lfh, 26, spec.rawName.size)
            putUInt16LE(lfh, 28, 0)
            System.arraycopy(spec.rawName, 0, lfh, 30, spec.rawName.size)
            out.write(lfh)
            out.write(payload)

            if (hasDd) {
                when (spec.dataDescriptor) {
                    DataDescriptorStyle.SIGNED_32 -> {
                        val dd = ByteArray(16)
                        putUInt32LE(dd, 0, 0x08074b50L)
                        putUInt32LE(dd, 4, crc)
                        putUInt32LE(dd, 8, compSize)
                        putUInt32LE(dd, 12, uncompSize)
                        out.write(dd)
                    }
                    DataDescriptorStyle.UNSIGNED_32 -> {
                        val dd = ByteArray(12)
                        putUInt32LE(dd, 0, crc)
                        putUInt32LE(dd, 4, compSize)
                        putUInt32LE(dd, 8, uncompSize)
                        out.write(dd)
                    }
                    DataDescriptorStyle.SIGNED_64 -> {
                        val dd = ByteArray(24)
                        putUInt32LE(dd, 0, 0x08074b50L)
                        putUInt32LE(dd, 4, crc)
                        putInt64LE(dd, 8, compSize)
                        putInt64LE(dd, 16, uncompSize)
                        out.write(dd)
                    }
                    DataDescriptorStyle.NONE -> Unit
                }
            }

            val cd = ByteArray(46 + spec.rawName.size)
            putUInt32LE(cd, 0, 0x02014b50L)
            putUInt16LE(cd, 4, 20)
            putUInt16LE(cd, 6, 20)
            putUInt16LE(cd, 8, spec.flags)
            putUInt16LE(cd, 10, spec.method)
            putUInt32LE(cd, 16, crc)
            putUInt32LE(cd, 20, compSize)
            putUInt32LE(cd, 24, uncompSize)
            putUInt16LE(cd, 28, spec.rawName.size)
            putUInt32LE(cd, 42, lfhOffset)
            System.arraycopy(spec.rawName, 0, cd, 46, spec.rawName.size)
            cdRecords += cd
        }

        val cdOffset = out.size()
        var cdSize = 0
        for (cd in cdRecords) {
            out.write(cd)
            cdSize += cd.size
        }
        val eocd = ByteArray(22)
        putUInt32LE(eocd, 0, 0x06054b50L)
        putUInt16LE(eocd, 8, specs.size)
        putUInt16LE(eocd, 10, specs.size)
        putUInt32LE(eocd, 12, cdSize.toLong())
        putUInt32LE(eocd, 16, cdOffset.toLong())
        out.write(eocd)
        return out.toByteArray()
    }

    private fun buildZipOutputStreamArchive(vararg entries: Pair<String, ByteArray>): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            for ((name, bytes) in entries) {
                zos.putNextEntry(ZipEntry(name))
                if (bytes.isNotEmpty()) zos.write(bytes)
                zos.closeEntry()
            }
        }
        return out.toByteArray()
    }

    private fun deflateRaw(input: ByteArray): ByteArray {
        val deflater = Deflater(Deflater.DEFAULT_COMPRESSION, true)
        return try {
            deflater.setInput(input)
            deflater.finish()
            val out = ByteArrayOutputStream()
            val buf = ByteArray(1024)
            while (!deflater.finished()) {
                val n = deflater.deflate(buf)
                if (n > 0) out.write(buf, 0, n)
            }
            out.toByteArray()
        } finally {
            deflater.end()
        }
    }

    private fun ascii(text: String): ByteArray = text.toByteArray(StandardCharsets.US_ASCII)

    private fun findLastSignature(bytes: ByteArray, signature: Long): Int {
        for (i in bytes.size - 4 downTo 0) {
            if (readUInt32LE(bytes, i) == signature) return i
        }
        return -1
    }

    private fun readUInt32LE(bytes: ByteArray, offset: Int): Long =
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

    private companion object {
        const val METHOD_STORED = 0
        const val METHOD_DEFLATED = 8
        const val FLAG_DATA_DESCRIPTOR = 0x0008
        const val FLAG_UTF8 = 0x0800
    }
}
