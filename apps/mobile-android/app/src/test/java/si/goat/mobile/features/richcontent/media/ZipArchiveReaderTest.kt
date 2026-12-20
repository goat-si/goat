package si.goat.mobile.features.richcontent.media

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.ByteArrayOutputStream
import java.util.zip.Deflater
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZipArchiveReaderTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Test
    fun isZipFile_matchesRnMimeAndExtensionRules() {
        assertTrue(isZipFile("bundle.zip", "application/octet-stream"))
        assertTrue(isZipFile("download", "application/zip"))
        assertTrue(isZipFile("download", "application/x-zip-compressed; charset=binary"))
        assertTrue(isZipFile("archive.ZIP?token=1", ""))
        assertFalse(isZipFile("archive.tar.gz", "application/gzip"))
        assertFalse(isZipFile("notes.txt", "text/plain"))
    }

    @Test
    fun readBoundedZipArchive_parsesEntriesBuildsCompressedTreeAndFilters() {
        val zipBytes = buildZip(
            "a/b/c/file2.txt" to "two".toByteArray(),
            "a/b/c/file10.txt" to "ten".toByteArray(),
            "a/b/c/file1.txt" to "one".toByteArray(),
            "README.md" to "# Title".toByteArray(),
        )

        val result = readBoundedZipArchive(zipBytes)
        assertTrue("Expected Ready, got $result", result is ZipReadResult.Ready)
        val archive = (result as ZipReadResult.Ready).archive
        assertEquals(4, archive.fileCount)

        val tree = buildZipTree(archive.entries)
        assertEquals(2, tree.size)
        // Directories come before files and single-child folders compress to "a/b/c".
        assertEquals("a/b/c", tree[0].label)
        assertEquals(3, tree[0].fileCount)
        // Natural numeric sort: file1, file2, file10.
        assertEquals(
            listOf("file1.txt", "file2.txt", "file10.txt"),
            tree[0].children.map { it.label },
        )
        assertEquals("README.md", tree[1].label)

        // Collapse folder hides its children.
        val collapsedRows = flattenZipTree(tree, collapsed = setOf("a/b/c"), query = "")
        assertEquals(listOf("a/b/c", "README.md"), collapsedRows.map { it.node.label })

        // Filter expands matching collapsed folders and hides non-matching items.
        val filteredRows = flattenZipTree(tree, collapsed = setOf("a/b/c"), query = "file10")
        assertEquals(listOf("a/b/c", "file10.txt"), filteredRows.map { it.node.label })

        // Long compressed folder prefix elides middle segments like RN zipFolderLabel.
        assertEquals(ZipFolderLabel("a/\u2026/c/", "d"), zipFolderLabel("a/b/c/d"))
        assertEquals(ZipFolderLabel("a/b/", "c"), zipFolderLabel("a/b/c"))
        assertEquals(ZipFolderLabel("", "src"), zipFolderLabel("src"))
    }

    @Test
    fun readBoundedZipArchive_rejectsZipBombByCompressionRatio() {
        // 512 KiB of zeroes compresses to < 1 KiB (ratio > 500x, well above 200x limit and 64 KiB floor).
        val bombPayload = ByteArray(512 * 1024)
        val zipBytes = buildZip("zeros.txt" to bombPayload, compressionLevel = Deflater.BEST_COMPRESSION)
        assertTrue("Compressed payload should be tiny", zipBytes.size < 2048)

        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val result = readBoundedZipArchive(zipBytes)
        assertTrue("Zip ratio bomb must be rejected as Corrupt, got $result", result is ZipReadResult.Corrupt)
        assertTrue(
            (result as ZipReadResult.Corrupt).resolveReason(resources).contains("compression ratio", ignoreCase = true),
        )
    }

    @Test
    fun readBoundedZipArchive_rejectsEntryExceedingMaxEntryBytesAndTotalCap() {
        val data = ByteArray(4096) { (it % 251).toByte() }
        val zipBytes = buildZip("big.bin" to data)

        val entryCapResult = readBoundedZipArchive(zipBytes, maxEntryBytes = 1024L, ratioFloor = 1024L * 1024L)
        assertTrue(entryCapResult is ZipReadResult.Corrupt)

        val totalCapResult = readBoundedZipArchive(zipBytes, maxTotalBytes = 2048L, ratioFloor = 1024L * 1024L)
        assertTrue(totalCapResult is ZipReadResult.Corrupt)

        val archiveCapResult = readBoundedZipArchive(zipBytes, maxArchiveBytes = 100L)
        assertEquals(ZipReadResult.TooLarge, archiveCapResult)
    }

    @Test
    fun readBoundedZipArchive_rejectsEntryCountOverCap() {
        val entries = (1..12).map { i -> "f$i.txt" to "x".toByteArray() }.toTypedArray()
        val zipBytes = buildZip(*entries)

        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val rejected = readBoundedZipArchive(zipBytes, maxEntries = 10)
        assertTrue(rejected is ZipReadResult.Corrupt)
        assertTrue((rejected as ZipReadResult.Corrupt).resolveReason(resources).contains("2,048"))

        val allowed = readBoundedZipArchive(zipBytes, maxEntries = 12)
        assertTrue(allowed is ZipReadResult.Ready)
    }

    @Test
    fun readBoundedZipArchive_rejectsPathTraversalAndHostileEntryNames() {
        val hostilePaths = listOf(
            "../etc/passwd",
            "dir/../../secret.txt",
            "./dot.txt",
            "dir/.. /sneaky.txt",
            "/etc/passwd",
            "windows\\backslash.txt",
            "C:drive.txt",
            "file.txt:ads",
            "dir/CON.txt",
            "NUL",
            "dir/lpt1.log",
            "bad\u0000nul.txt",
            "bidi\u202Etxt.exe",
            "empty//segment.txt",
            "a/".repeat(ARCHIVE_MAX_DEPTH + 1) + "deep.txt",
            "x".repeat(ARCHIVE_MAX_PATH_LENGTH + 1) + ".txt",
        )

        for (badPath in hostilePaths) {
            val validation = validateArchiveEntryPath(badPath)
            assertTrue("Expected '$badPath' to be rejected", validation is ArchivePathValidationResult.Invalid)
        }

        // End-to-end ZipInputStream rejection of a zip-slip archive.
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val zipSlipBytes = buildZip("../evil.txt" to "pwn".toByteArray())
        val slipResult = readBoundedZipArchive(zipSlipBytes)
        assertTrue("Zip-slip entry must be rejected", slipResult is ZipReadResult.Corrupt)
        assertTrue((slipResult as ZipReadResult.Corrupt).resolveReason(resources).contains("zip-slip", ignoreCase = true))
    }

    @Test
    fun readBoundedZipArchive_rejectsPathCollisionsAndCorruptNonZipBytes() {
        // Case-insensitive duplicate file names.
        val dupZip = buildZip("Readme.md" to "a".toByteArray(), "readme.md" to "b".toByteArray())
        assertTrue(readBoundedZipArchive(dupZip) is ZipReadResult.Corrupt)

        // File colliding with directory prefix.
        val fileDirZip = buildZip("docs" to "file".toByteArray(), "docs/index.md" to "child".toByteArray())
        assertTrue(readBoundedZipArchive(fileDirZip) is ZipReadResult.Corrupt)

        // Non-ZIP garbage bytes must fail cleanly as Corrupt (not silently empty).
        val garbage = readBoundedZipArchive("this is not a zip".toByteArray())
        assertTrue(garbage is ZipReadResult.Corrupt)
    }

    private fun buildZip(
        vararg entries: Pair<String, ByteArray>,
        compressionLevel: Int = Deflater.DEFAULT_COMPRESSION,
    ): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            zos.setLevel(compressionLevel)
            for ((name, bytes) in entries) {
                zos.putNextEntry(ZipEntry(name))
                zos.write(bytes)
                zos.closeEntry()
            }
        }
        return out.toByteArray()
    }
}
