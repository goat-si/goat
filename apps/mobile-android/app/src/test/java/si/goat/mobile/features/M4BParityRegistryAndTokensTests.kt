package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.gitwrite.CONFIRMATION_TTL_MS
import si.goat.mobile.features.gitwrite.M4BParityClients
import si.goat.mobile.features.gitwrite.M4BRoute
import si.goat.mobile.features.gitwrite.M4BRouteRegistry
import si.goat.mobile.features.gitwrite.MAX_COMMIT_BODY_BYTES
import si.goat.mobile.features.gitwrite.MAX_COMMIT_SUBJECT_CHARS
import si.goat.mobile.features.liveview.MAX_LIVE_VIEW_DIMENSION
import si.goat.mobile.features.liveview.MAX_LIVE_VIEW_SCROLL_DELTA
import si.goat.mobile.features.liveview.MAX_LIVE_VIEW_SWIPE_DURATION_MS
import si.goat.mobile.features.liveview.MAX_LIVE_VIEW_TEXT_CHARS
import si.goat.mobile.features.liveview.MIN_LIVE_VIEW_SWIPE_DURATION_MS
import si.goat.mobile.features.mediastudio.DEFAULT_PREVIEW_CACHE_MAX_BYTES
import si.goat.mobile.features.mediastudio.DEFAULT_PREVIEW_CACHE_MAX_ENTRIES
import si.goat.mobile.features.mediastudio.MAX_MEDIA_PROMPT_CHARS
import si.goat.mobile.features.mediastudio.MediaGalleryFilter
import si.goat.mobile.features.memory.MAX_MEMORY_CONTENT_BYTES
import si.goat.mobile.features.memory.MAX_MUTATION_QUEUE
import si.goat.mobile.features.notes.MAX_NOTE_BODY_BYTES
import si.goat.mobile.features.notes.MAX_NOTE_TITLE_CHARS
import si.goat.mobile.features.notes.MAX_TAG_CHARS

@OptIn(ExperimentalCoroutinesApi::class)
class M4BParityRegistryAndTokensTests {

    @Test
    fun routeRegistryExposesExactlyFiveDisjointParitySurfaces() {
        assertEquals(
            listOf(
                M4BRoute.GIT_WRITE,
                M4BRoute.NOTES,
                M4BRoute.MEMORY,
                M4BRoute.MEDIA_STUDIO,
                M4BRoute.LIVE_VIEW,
            ),
            M4BRouteRegistry.allRoutes,
        )
        assertEquals(5, M4BRouteRegistry.descriptors.size)

        val expectedPaths = listOf(
            "m4b/git-write",
            "m4b/notes",
            "m4b/memory",
            "m4b/media-studio",
            "m4b/live-view",
        )
        assertEquals(expectedPaths, M4BRouteRegistry.descriptors.map { it.routePath })

        val expectedDomainKeys = listOf(
            "git_write",
            "notes",
            "memory",
            "media_studio",
            "live_view",
        )
        assertEquals(expectedDomainKeys, M4BRouteRegistry.descriptors.map { it.domainKey })

        // Ensure strict disjointness from M4-A route namespaces.
        val m4aPaths = listOf(
            "m4a/diff-viewer",
            "m4a/files",
            "m4a/terminal",
            "m4a/pull-requests",
            "diff",
            "files",
        )
        for (m4aPath in m4aPaths) {
            assertNull(M4BRouteRegistry.resolvePath(m4aPath))
            assertFalse(M4BRouteRegistry.handlesPath(m4aPath))
        }
    }

    @Test
    fun routeResolutionNormalizesSlashesCaseAndDomainKeys() {
        assertEquals(M4BRoute.GIT_WRITE, M4BRouteRegistry.resolvePath("/m4b/git-write/"))
        assertEquals(M4BRoute.NOTES, M4BRouteRegistry.resolvePath("  M4B/NOTES  "))
        assertEquals(M4BRoute.MEMORY, M4BRouteRegistry.resolvePath("m4b/memory"))
        assertEquals(M4BRoute.MEDIA_STUDIO, M4BRouteRegistry.resolvePath("m4b/media-studio"))
        assertEquals(M4BRoute.LIVE_VIEW, M4BRouteRegistry.resolvePath("/m4b/live-view"))

        assertEquals(M4BRoute.GIT_WRITE, M4BRouteRegistry.resolveDomainKey("git_write"))
        assertEquals(M4BRoute.NOTES, M4BRouteRegistry.resolveDomainKey("NOTES"))
        assertEquals(M4BRoute.MEMORY, M4BRouteRegistry.resolveDomainKey("memory"))
        assertEquals(M4BRoute.MEDIA_STUDIO, M4BRouteRegistry.resolveDomainKey("media_studio"))
        assertEquals(M4BRoute.LIVE_VIEW, M4BRouteRegistry.resolveDomainKey("live_view"))
        assertNull(M4BRouteRegistry.resolveDomainKey("terminal"))
    }

    @Test
    fun safetyGateMetadataFlagsDestructiveAndFailClosedDomains() {
        assertTrue(M4BRouteRegistry.descriptor(M4BRoute.GIT_WRITE).hasSafetyGate)
        assertTrue(M4BRouteRegistry.descriptor(M4BRoute.LIVE_VIEW).hasSafetyGate)
        assertFalse(M4BRouteRegistry.descriptor(M4BRoute.NOTES).hasSafetyGate)
        assertFalse(M4BRouteRegistry.descriptor(M4BRoute.MEMORY).hasSafetyGate)
        assertFalse(M4BRouteRegistry.descriptor(M4BRoute.MEDIA_STUDIO).hasSafetyGate)
    }

    @Test
    fun previewClientsFactoryHydratesAllFiveDomains() = runTest(UnconfinedTestDispatcher()) {
        val clients = M4BParityClients.preview()

        val gitSnapshot = clients.gitWrite.loadSnapshot()
        assertTrue(gitSnapshot.currentBranch.isNotEmpty())

        val notesCatalog = clients.notes.loadCatalog()
        assertTrue(notesCatalog.isNotEmpty())

        val memorySnapshot = clients.memory.loadSnapshot()
        assertTrue(memorySnapshot.entries.isNotEmpty())

        val mediaSnapshot = clients.mediaStudio.loadSnapshot(MediaGalleryFilter())
        assertTrue(mediaSnapshot.assets.isNotEmpty())

        val liveSessions = clients.liveView.listSessions()
        assertTrue(liveSessions.isNotEmpty())
    }

    @Test
    fun domainConstantsMatchRustM1H2AndIosSsot1To1() {
        assertEquals(500, MAX_COMMIT_SUBJECT_CHARS)
        assertEquals(65_536, MAX_COMMIT_BODY_BYTES)
        assertEquals(60_000L, CONFIRMATION_TTL_MS)

        assertEquals(256, MAX_NOTE_TITLE_CHARS)
        assertEquals(262_144, MAX_NOTE_BODY_BYTES)
        assertEquals(64, MAX_TAG_CHARS)

        assertEquals(65_536, MAX_MEMORY_CONTENT_BYTES)
        assertEquals(128, MAX_MUTATION_QUEUE)

        assertEquals(8_192, MAX_MEDIA_PROMPT_CHARS)
        assertEquals(67_108_864L, DEFAULT_PREVIEW_CACHE_MAX_BYTES)
        assertEquals(128, DEFAULT_PREVIEW_CACHE_MAX_ENTRIES)

        assertEquals(16_384, MAX_LIVE_VIEW_DIMENSION)
        assertEquals(10_000, MAX_LIVE_VIEW_TEXT_CHARS)
        assertEquals(4_096.0, MAX_LIVE_VIEW_SCROLL_DELTA, 0.0)
        assertEquals(10, MIN_LIVE_VIEW_SWIPE_DURATION_MS)
        assertEquals(5_000, MAX_LIVE_VIEW_SWIPE_DURATION_MS)
    }
}
