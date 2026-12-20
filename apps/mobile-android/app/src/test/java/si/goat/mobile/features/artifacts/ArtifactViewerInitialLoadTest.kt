package si.goat.mobile.features.artifacts

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult

class ArtifactViewerInitialLoadTest {
    private class MemoryKv : ArtifactKeyValueStore {
        val map = linkedMapOf<String, String>()
        override fun read(key: String): String? = map[key]
        override fun write(key: String, value: String) { map[key] = value }
        override fun remove(key: String) { map.remove(key) }
        override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
    }

    private val args = ArtifactViewerRouteArgs(environmentId = "env-1", machineLabel = "Mac mini", artifactId = "art_1")
    private val other = ArtifactRecord(
        artifactId = "art_2", title = "Other", kind = "markdown", latestVersion = 1, latestVersionId = "art_2_v1",
        updatedAtMs = 1L, createdAtMs = 1L, starred = false, versionCount = 1, pinnedCount = null,
    )

    private fun host(result: HostCallResult<ArtifactDetail>) = object : GoatRichContentHost {
        override suspend fun getArtifact(environmentId: String, artifactId: String) = result
    }

    @Test
    fun aRefusedFirstReadClearsTheOfflineCopiesAndEndsFailed() = runTest {
        val kv = MemoryKv()
        val cache = createArtifactCache(kv, "env-1")
        cache.writeList(listOf(other), now = 1L)
        val statuses = mutableListOf<InitialLoadStatus>()
        var opened: ArtifactRecord? = null
        loadInitialArtifact(
            host(HostCallResult.Failure(HostCallError(code = "permission"))), cache, args,
            connected = true, connecting = false, onStatus = { statuses += it },
        ) { opened = it }
        assertEquals(listOf(InitialLoadStatus.LOADING, InitialLoadStatus.FAILED), statuses)
        assertNull(opened)
        assertNull(cache.readList())
    }

    @Test
    fun anOfflineFirstOpenWaitsWhileConnectingAndFailsOtherwise() = runTest {
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val statuses = mutableListOf<InitialLoadStatus>()
        loadInitialArtifact(host(HostCallResult.Failure(HostCallError(code = "x"))), cache, args, false, true, { statuses += it }) {}
        loadInitialArtifact(host(HostCallResult.Failure(HostCallError(code = "x"))), cache, args, false, false, { statuses += it }) {}
        assertEquals(listOf(InitialLoadStatus.WAITING, InitialLoadStatus.FAILED), statuses)
    }
}
