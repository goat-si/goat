package si.goat.mobile.features.artifacts

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord

class ArtifactCacheTest {

    private class FakeKvStore : ArtifactKeyValueStore {
        val data = linkedMapOf<String, String>()
        override fun read(key: String): String? = data[key]
        override fun write(key: String, value: String) { data[key] = value }
        override fun remove(key: String) { data.remove(key) }
        override fun keys(prefix: String): List<String> = data.keys.filter { it.startsWith(prefix) }
    }

    private fun record(id: String, title: String = id, updatedAtMs: Long = 1L) = ArtifactRecord(
        artifactId = id,
        title = title,
        kind = "markdown",
        latestVersion = 1,
        latestVersionId = "artv_$id",
        updatedAtMs = updatedAtMs,
        createdAtMs = 1L,
    )

    private fun version(id: String = "art_a", n: Int = 1, pinned: Boolean = false) = ArtifactVersionRecord(
        artifactId = id,
        version = n,
        versionId = "artv_$n",
        contentSha256 = "sha$n",
        rawBytes = 10L,
        pinned = pinned,
        change = if (n == 1) "create" else "patch",
        createdAtMs = n.toLong(),
    )

    private fun detail(id: String, pinned: Boolean = false) = ArtifactDetail(
        artifact = record(id, id, 1L),
        versions = listOf(version(id, 1, pinned)),
    )

    @Test
    fun listDetailAndText_roundTripAndComputePinnedIds() {
        val kv = FakeKvStore()
        val cache = createArtifactCache(kv, "env")
        val rA = record("art_a", "A", 10L)
        val rB = record("art_b", "B", 20L)
        cache.writeList(listOf(rA, rB), now = 100L, complete = true)
        cache.writeDetail(detail("art_a", pinned = true), now = 101L)
        cache.writeDetail(detail("art_b", pinned = false), now = 102L)
        cache.writeText("art_a", "artv_1", "sha1", "hello\nworld", now = 103L)

        assertEquals(CachedEntry(listOf(rA, rB), 100L), cache.readList())
        assertEquals(CachedEntry(detail("art_a", pinned = true), 101L), cache.readDetail("art_a"))
        assertEquals(CachedEntry("hello\nworld", 103L), cache.readText("art_a", "artv_1", "sha1"))
        assertEquals(setOf("art_a"), cache.pinnedIds(listOf(rA, rB)))
    }

    @Test
    fun writeList_completePrunesDeletedArtifacts_incompletePreservesUnlisted() {
        val kv = FakeKvStore()
        val cache = createArtifactCache(kv, "env")
        val rA = record("art_a")
        val rB = record("art_b")
        cache.writeList(listOf(rA, rB), now = 1L, complete = true)
        cache.writeDetail(detail("art_a"), now = 2L)
        cache.writeDetail(detail("art_b"), now = 3L)
        cache.writeText("art_a", "artv_1", "sha1", "alpha", now = 4L)
        cache.writeText("art_b", "artv_1", "sha1", "beta", now = 5L)

        // Incomplete list keeps art_b reachable offline.
        cache.writeList(listOf(rA), now = 6L, complete = false)
        assertEquals(listOf("art_a", "art_b"), cache.readList()?.value?.map { it.artifactId })
        assertNotNull(cache.readDetail("art_b"))
        assertNotNull(cache.readText("art_b", "artv_1", "sha1"))

        // Complete list without art_b drops art_b's detail and texts.
        cache.writeList(listOf(rA), now = 7L, complete = true)
        assertEquals(listOf("art_a"), cache.readList()?.value?.map { it.artifactId })
        assertNull(cache.readDetail("art_b"))
        assertNull(cache.readText("art_b", "artv_1", "sha1"))
        assertNotNull(cache.readDetail("art_a"))
        assertNotNull(cache.readText("art_a", "artv_1", "sha1"))
    }

    @Test
    fun writeText_enforcesMaxTextCountLru() {
        val kv = FakeKvStore()
        val cache = createArtifactCache(kv, "env")
        for (i in 0..ARTIFACT_CACHE_MAX_TEXTS) {
            cache.writeText("art_a", "artv_$i", "sha", "text-$i", now = i.toLong())
        }
        assertNull(cache.readText("art_a", "artv_0", "sha"))
        assertEquals("text-1", cache.readText("art_a", "artv_1", "sha")?.value)
        assertEquals("text-$ARTIFACT_CACHE_MAX_TEXTS", cache.readText("art_a", "artv_$ARTIFACT_CACHE_MAX_TEXTS", "sha")?.value)

        // Re-writing artv_1 moves it to newest, so next write evicts artv_2.
        cache.writeText("art_a", "artv_1", "sha", "text-1", now = 100L)
        cache.writeText("art_a", "artv_next", "sha", "next", now = 101L)
        assertNotNull(cache.readText("art_a", "artv_1", "sha"))
        assertNull(cache.readText("art_a", "artv_2", "sha"))
    }

    @Test
    fun writeText_enforcesPerTextAndTotalByteBoundsIncludingUtf8AndEscaping() {
        val kv = FakeKvStore()
        val cache = createArtifactCache(kv, "env")

        // Past per-text limit (ASCII).
        cache.writeText("art_a", "artv_big_ascii", "sha", "x".repeat(ARTIFACT_CACHE_MAX_TEXT_BYTES + 1), now = 1L)
        assertNull(cache.readText("art_a", "artv_big_ascii", "sha"))

        // Korean UTF-8: 400,000 * 3 bytes = 1,200,000 > 1 MiB.
        cache.writeText("art_a", "artv_big_ko", "sha", "가".repeat(400_000), now = 2L)
        assertNull(cache.readText("art_a", "artv_big_ko", "sha"))

        // Total byte bound (1 MiB): three 360,000-byte Korean texts evict the oldest.
        for (i in 0 until 3) {
            cache.writeText("art_a", "artv_ko_$i", "sha", "나".repeat(120_000), now = 10L + i)
        }
        assertNull(cache.readText("art_a", "artv_ko_0", "sha"))
        assertNotNull(cache.readText("art_a", "artv_ko_1", "sha"))
        assertNotNull(cache.readText("art_a", "artv_ko_2", "sha"))
        assertEquals(1024 * 1024, ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES)
    }

    @Test
    fun aFullMiBIsReadableOffline() {
        val cache = createArtifactCache(FakeKvStore(), "env")
        // The longest text the host stores, once of plain letters and once of line breaks that take twice the room.
        for ((version, text) in listOf("artv_1" to "x".repeat(1024 * 1024), "artv_2" to "\n".repeat(1024 * 1024))) {
            cache.writeText("art_a", version, "sha", text, now = 1L)
            assertEquals(text, cache.readText("art_a", version, "sha")?.value)
        }
        assertNull("the total stays bounded, so the older one made room", cache.readText("art_a", "artv_1", "sha"))
    }

    @Test
    fun writeText_countsLegacyIndexEntriesWithoutSizesAtMaxTextBytes() {
        val kv = FakeKvStore()
        val oldKeys = listOf("artv_old1", "artv_old2").map { "artifacts:v1:env:text:art_a:$it:sha" }
        oldKeys.forEach { key -> kv.write(key, """{"value":"old","savedAtMs":1}""") }
        kv.write("artifacts:v1:env:text-index", """{"keys":["${oldKeys[0]}","${oldKeys[1]}"]}""")

        val cache = createArtifactCache(kv, "env")
        cache.writeText("art_a", "artv_new", "sha", "n".repeat(1024), now = 2L)
        assertNotNull(cache.readText("art_a", "artv_new", "sha"))
        assertNull(cache.readText("art_a", "artv_old1", "sha"))
        assertEquals("old", cache.readText("art_a", "artv_old2", "sha")?.value)
    }

    @Test
    fun remove_deletesArtifactEntriesAndPreservesTextIndexSizes() {
        val kv = FakeKvStore()
        val cache = createArtifactCache(kv, "env")
        cache.writeList(listOf(record("art_a"), record("art_b")), now = 1L, complete = true)
        cache.writeDetail(detail("art_a"), now = 1L)
        cache.writeText("art_a", "artv_1", "sha", "a", now = 1L)
        cache.writeText("art_b", "artv_1", "sha", "b", now = 2L)

        cache.remove("art_a")

        assertNull(cache.readDetail("art_a"))
        assertNull(cache.readText("art_a", "artv_1", "sha"))
        assertEquals("b", cache.readText("art_b", "artv_1", "sha")?.value)
        assertEquals(listOf("art_b"), cache.readList()?.value?.map { it.artifactId })
        val indexRaw = kv.read("artifacts:v1:env:text-index")
        assertNotNull(indexRaw)
        assertTrue(indexRaw!!.contains("artifacts:v1:env:text:art_b:artv_1:sha"))
        assertFalse(indexRaw.contains("art_a"))
        assertTrue(indexRaw.contains("\"sizes\""))
    }

    @Test
    fun writeDetail_enforcesMaxDetailsLru() {
        val kv = FakeKvStore()
        val cache = createArtifactCache(kv, "env")
        for (i in 0..ARTIFACT_CACHE_MAX_DETAILS) {
            cache.writeDetail(detail("art_$i"), now = i.toLong())
        }
        assertNull(cache.readDetail("art_0"))
        assertEquals(detail("art_1"), cache.readDetail("art_1")?.value)

        // Touching art_1 makes art_2 the oldest.
        cache.writeDetail(detail("art_1"), now = 100L)
        cache.writeDetail(detail("art_new"), now = 101L)
        assertNotNull(cache.readDetail("art_1"))
        assertNull(cache.readDetail("art_2"))
    }

    @Test
    fun clear_closesCacheAndDeletesScopedKeysOnly() {
        val kv = FakeKvStore()
        kv.write("other:key", "keep")
        var cleared = false
        val cache = createArtifactCache(kv, "env", onClear = { cleared = true })
        cache.writeList(listOf(record("art_a")), now = 1L, complete = true)
        cache.writeDetail(detail("art_a"), now = 2L)
        cache.writeText("art_a", "artv_1", "sha", "body", now = 3L)

        cache.clear()

        assertTrue(cleared)
        assertFalse(cache.current())
        assertNull(cache.readList())
        assertNull(cache.readDetail("art_a"))
        assertNull(cache.readText("art_a", "artv_1", "sha"))
        assertEquals("keep", kv.read("other:key"))
        assertEquals(emptyList<String>(), kv.keys("artifacts:v1:env"))
    }

    @Test
    fun ttlExpiry_hidesExpiredEntries() {
        val kv = FakeKvStore()
        var now = 1_000L
        val cache = createArtifactCache(kv, "env", ttlMs = 500L, clock = { now })
        cache.writeText("art_a", "artv_1", "sha", "fresh", now = now)
        assertEquals("fresh", cache.readText("art_a", "artv_1", "sha")?.value)
        now += 500L
        assertNull(cache.readText("art_a", "artv_1", "sha"))
    }
}
