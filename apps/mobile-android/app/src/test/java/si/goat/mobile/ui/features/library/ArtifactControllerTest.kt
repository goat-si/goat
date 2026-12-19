package si.goat.mobile.ui.features.library

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.PreviewArtifactsStore
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.core.ArtifactAccessDeniedException

class ArtifactControllerTest {
    @Test fun unboundListReportsUnavailable() = runBlocking {
        val controller = ArtifactsListController(null, "machine", this)
        controller.load(true)
        assertTrue(controller.state.value.failed)
        assertNull(controller.state.value.records)
    }
    @Test fun viewerReadsTheSelectedVersion() = runBlocking {
        val client = PreviewArtifactsStore()
        val record = client.listArtifacts("machine").first()
        val controller = ArtifactViewerController(client, "machine", record.id, record.latestVersion, this)
        controller.load(); yield(); yield()
        assertEquals(2, controller.state.value.selected)
        assertTrue(controller.state.value.text!!.contains("latest release"))
        controller.select(1); yield()
        assertTrue(controller.state.value.text!!.contains("Earlier release"))
    }
    @Test fun slowOldVersionCannotReplaceTheSelectedVersion() = runBlocking {
        val preview = PreviewArtifactsStore()
        val oldRead = CompletableDeferred<Unit>()
        val client = object : GoatArtifactsClient by preview {
            override suspend fun readArtifactText(environmentId: String, id: String, version: Int): String {
                if (version == 1) withContext(NonCancellable) { oldRead.await() }
                return preview.readArtifactText(environmentId, id, version)
            }
        }
        val record = client.listArtifacts("machine").first()
        val controller = ArtifactViewerController(client, "machine", record.id, 2, this)
        controller.load(); yield(); yield()
        controller.select(1); yield()
        controller.select(2); yield()
        oldRead.complete(Unit); yield(); yield()
        assertEquals(2, controller.state.value.selected)
        assertTrue(controller.state.value.text!!.contains("latest release"))
    }

    @Test fun failedListCanBeRetried() = runBlocking {
        val preview = PreviewArtifactsStore()
        var calls = 0
        val client = object : GoatArtifactsClient by preview {
            override suspend fun listArtifacts(environmentId: String): List<si.goat.mobile.core.ArtifactRecord> {
                calls++
                if (calls == 1) error("Host busy")
                return preview.listArtifacts(environmentId)
            }
        }
        val controller = ArtifactsListController(client, "machine", this)
        controller.load(true); yield()
        assertTrue(controller.state.value.failed)
        assertEquals("Host busy", controller.state.value.failureMessage)
        controller.load(true); yield()
        assertFalse(controller.state.value.failed)
        assertEquals(6, controller.state.value.records!!.size)
    }

    @Test fun offlineSelectionOnlyShowsPreviouslyReadVersions() = runBlocking {
        val client = PreviewArtifactsStore()
        val record = client.listArtifacts("machine").first()
        val controller = ArtifactViewerController(client, "machine", record.id, record.latestVersion, this)
        controller.load(); yield(); yield()
        controller.selectOffline(1)
        assertNull(controller.state.value.text)
        controller.selectOffline(2)
        assertTrue(controller.state.value.text!!.contains("latest release"))
    }

    @Test fun accessDenialClearsPreviouslyReadContent() = runBlocking {
        val preview = PreviewArtifactsStore()
        val client = object : GoatArtifactsClient by preview {
            override suspend fun readArtifactText(environmentId: String, id: String, version: Int): String {
                if (version == 1) throw ArtifactAccessDeniedException()
                return preview.readArtifactText(environmentId, id, version)
            }
        }
        val record = client.listArtifacts("machine").first()
        val controller = ArtifactViewerController(client, "machine", record.id, 2, this)
        controller.load(); yield(); yield()
        assertNotNull(controller.state.value.text)
        controller.select(1); yield()
        assertEquals("Could not load artifacts", controller.state.value.error)
        assertTrue(controller.state.value.denied)
        assertNull(controller.state.value.detail)
        controller.selectOffline(2)
        assertNull(controller.state.value.text)
    }

    @Test fun oversizedTextIsNotKeptForOfflineUse() = runBlocking {
        val preview = PreviewArtifactsStore()
        val client = object : GoatArtifactsClient by preview {
            override suspend fun readArtifactText(environmentId: String, id: String, version: Int): String =
                if (version == 1) "x".repeat(512 * 1024 + 1) else preview.readArtifactText(environmentId, id, version)
        }
        val record = client.listArtifacts("machine").first()
        val controller = ArtifactViewerController(client, "machine", record.id, 2, this)
        controller.load(); yield(); yield()
        controller.select(1); yield()
        assertNotNull(controller.state.value.text)
        controller.selectOffline(2)
        controller.selectOffline(1)
        assertNull(controller.state.value.text)
    }

    @Test fun accessDenialRejectsLateMutationResults() = runBlocking {
        val preview = PreviewArtifactsStore()
        val release = CompletableDeferred<Unit>()
        val client = object : GoatArtifactsClient by preview {
            override suspend fun renameArtifact(environmentId: String, id: String, title: String): si.goat.mobile.core.ArtifactDetail {
                try { release.await() } catch (_: CancellationException) { withContext(NonCancellable) { release.await() } }
                return preview.renameArtifact(environmentId, id, title)
            }
            override suspend fun readArtifactText(environmentId: String, id: String, version: Int): String {
                if (version == 1) throw ArtifactAccessDeniedException()
                return preview.readArtifactText(environmentId, id, version)
            }
        }
        val record = client.listArtifacts("machine").first()
        val controller = ArtifactViewerController(client, "machine", record.id, 2, this)
        var callback = false
        controller.load(); yield(); yield()
        controller.rename("Changed") { callback = true }; yield()
        controller.select(1); yield()
        release.complete(Unit); yield(); yield()
        assertNull(controller.state.value.detail)
        assertEquals("Could not load artifacts", controller.state.value.error)
        assertFalse(callback)
    }

    @Test fun deniedListIsDistinctFromRetryableFailure() = runBlocking {
        val preview = PreviewArtifactsStore()
        val client = object : GoatArtifactsClient by preview {
            override suspend fun listArtifacts(environmentId: String): List<si.goat.mobile.core.ArtifactRecord> = throw ArtifactAccessDeniedException()
        }
        val controller = ArtifactsListController(client, "machine", this)
        controller.load(true); yield()
        assertTrue(controller.state.value.denied)
        assertEquals("", controller.state.value.failureMessage)
        assertNull(controller.state.value.records)
    }

}
