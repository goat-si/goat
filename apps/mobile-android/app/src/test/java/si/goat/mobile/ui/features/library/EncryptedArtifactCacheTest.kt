package si.goat.mobile.ui.features.library

import org.junit.Assert.*
import org.junit.Test
import org.json.JSONObject
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ArtifactDetail
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.ArtifactVersion
import si.goat.mobile.core.EncryptedArtifactCache
import si.goat.mobile.cutover.SecureSecretStore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class EncryptedArtifactCacheTest {
    private class Store : SecureSecretStore {
        val entries = mutableMapOf<String, String>()
        override fun getString(key: String) = entries[key]
        override fun putString(key: String, value: String): Boolean { entries[key] = value; return true }
        override fun remove(key: String): Boolean { entries.remove(key); return true }
        override fun contains(key: String) = key in entries
    }

    @Test fun persistsOnlyOpenedTextAndIsolatesPairings() {
        val store = Store()
        val first = EncryptedArtifactCache(store, "pairing-a")
        val record = ArtifactRecord("id", "Title", "markdown", 1, 10)
        first.writeList(listOf(record))
        first.writeDetail(ArtifactDetail(record, listOf(ArtifactVersion(1, true, "not opened"))))
        assertNull(first.readText("id", 1))
        assertEquals("", first.readDetail("id")!!.versions.single().text)
        first.writeText("id", 1, "opened")
        val reopened = EncryptedArtifactCache(store, "pairing-a")
        assertEquals(listOf(record), reopened.readList())
        assertEquals("opened", reopened.readText("id", 1))
        assertNull(EncryptedArtifactCache(store, "pairing-b").readList())
        reopened.clear()
        first.writeText("id", 1, "late response")
        assertNull(first.readText("id", 1))
        assertNull(EncryptedArtifactCache(store, "pairing-a").readText("id", 1))
    }

    @Test fun enforcesTextAndDetailBoundsAndExpiry() {
        val store = Store()
        var clock = 1L
        val cache = EncryptedArtifactCache(store, "scope") { clock++ }
        repeat(33) { i ->
            val record = ArtifactRecord("id-$i", "Title", "code", 1, 1)
            cache.writeDetail(ArtifactDetail(record, listOf(ArtifactVersion(1, false, ""))))
        }
        assertNull(cache.readDetail("id-0"))
        assertNotNull(cache.readDetail("id-32"))
        repeat(17) { cache.writeText("text-$it", 1, "body") }
        assertNull(cache.readText("text-0", 1))
        assertEquals("body", cache.readText("text-16", 1))
        cache.writeText("large", 1, "x".repeat(512 * 1024))
        assertNull(cache.readText("large", 1))
        repeat(3) { cache.writeText("bulk-$it", 1, "x".repeat(400 * 1024)) }
        assertNull(cache.readText("bulk-0", 1))
        assertNotNull(cache.readText("bulk-2", 1))
        clock += 7L * 24 * 60 * 60 * 1000
        assertNull(cache.readDetail("id-32"))
        assertNull(cache.readText("text-16", 1))
    }

    @Test fun textLimitCountsStoredJsonBytesWithoutIndexMetadata() {
        val cache = EncryptedArtifactCache(Store(), "exact-boundary") { 1L }
        val overhead = JSONObject().put("value", "").put("savedAtMs", 1L).toString().toByteArray(Charsets.UTF_8).size
        val max = "x".repeat(512 * 1024 - overhead)
        cache.writeText("fits", 1, max)
        cache.writeText("too-large", 1, max + "x")
        assertEquals(max, cache.readText("fits", 1))
        assertNull(cache.readText("too-large", 1))
    }
}
