package si.goat.mobile.ui.features.library

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.PreviewArtifactsStore

class PreviewArtifactsStoreTest {
    @Test fun editsAreMachineScopedAndDeleteRejectsStaleVersion() = runBlocking {
        val store = PreviewArtifactsStore()
        val first = store.listArtifacts("one").first()
        store.renameArtifact("one", first.id, "Renamed")
        assertEquals(first.title, store.getArtifact("two", first.id).artifact.title)
        try {
            store.deleteArtifact("one", first.id, first.latestVersion + 1)
            fail("stale deletion was accepted")
        } catch (_: IllegalArgumentException) { }
        assertEquals("Renamed", store.getArtifact("one", first.id).artifact.title)
        store.deleteArtifact("one", first.id, first.latestVersion)
        assertEquals(5, store.listArtifacts("one").size)
        assertEquals(6, store.listArtifacts("two").size)
    }
    @Test fun mutationsUpdateVersionAndPinState() = runBlocking {
        val store = PreviewArtifactsStore()
        val record = store.listArtifacts("machine").first()
        val unpinned = store.setArtifactPinned("machine", record.id, 1, false)
        assertEquals(0, unpinned.artifact.pinnedCount)
        val starred = store.setArtifactStarred("machine", record.id, true)
        assertTrue(starred.artifact.starred)
        val restored = store.restoreArtifact("machine", record.id, 1, record.latestVersion)
        assertEquals(record.latestVersion + 1, restored.artifact.latestVersion)
        assertEquals(store.readArtifactText("machine", record.id, 1), store.readArtifactText("machine", record.id, restored.artifact.latestVersion))
        try {
            store.restoreArtifact("machine", record.id, 1, record.latestVersion)
            fail("stale restore was accepted")
        } catch (_: IllegalArgumentException) { }
    }

}
