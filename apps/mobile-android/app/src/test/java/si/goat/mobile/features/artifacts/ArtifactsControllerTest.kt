package si.goat.mobile.features.artifacts

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactDeleted
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ArtifactsControllerTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private val strings: ArtifactStrings by lazy {
        ResourcesArtifactStrings(ApplicationProvider.getApplicationContext<Context>().resources)
    }

    private class MemoryKv : ArtifactKeyValueStore {
        private val map = linkedMapOf<String, String>()
        override fun read(key: String): String? = map[key]
        override fun write(key: String, value: String) { map[key] = value }
        override fun remove(key: String) { map.remove(key) }
        override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
    }

    private class FakeHost : GoatRichContentHost {
        var listHandler: suspend (String) -> HostCallResult<ArtifactListRead> = {
            HostCallResult.Success(ArtifactListRead(emptyList(), complete = true))
        }
        var getHandler: suspend (String, String) -> HostCallResult<ArtifactDetail> = { _, _ ->
            HostCallResult.Failure(HostCallError(code = "artifact_not_found"))
        }
        var readTextHandler: suspend (String, String, Int) -> HostCallResult<ArtifactText> = { _, _, _ ->
            HostCallResult.Failure(HostCallError(code = "version_not_found"))
        }
        var setPinnedHandler: suspend (String, String, Int, Boolean) -> HostCallResult<ArtifactDetail> = { _, _, _, _ ->
            HostCallResult.Failure(HostCallError(code = "not_attached"))
        }
        var renameHandler: suspend (String, String, String) -> HostCallResult<ArtifactDetail> = { _, _, _ ->
            HostCallResult.Failure(HostCallError(code = "not_attached"))
        }
        var setStarredHandler: suspend (String, String, Boolean) -> HostCallResult<ArtifactDetail> = { _, _, _ ->
            HostCallResult.Failure(HostCallError(code = "not_attached"))
        }
        var deleteHandler: suspend (String, String, Int) -> HostCallResult<ArtifactDeleted> = { _, _, _ ->
            HostCallResult.Failure(HostCallError(code = "not_attached"))
        }
        var restoreHandler: suspend (String, String, Int, Int) -> HostCallResult<ArtifactWrite> = { _, _, _, _ ->
            HostCallResult.Failure(HostCallError(code = "not_attached"))
        }

        override suspend fun listArtifacts(environmentId: String) = listHandler(environmentId)
        override suspend fun getArtifact(environmentId: String, artifactId: String) = getHandler(environmentId, artifactId)
        override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) =
            readTextHandler(environmentId, artifactId, version)
        override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean) =
            setPinnedHandler(environmentId, artifactId, version, pinned)
        override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String) =
            renameHandler(environmentId, artifactId, title)
        override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean) =
            setStarredHandler(environmentId, artifactId, starred)
        override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int) =
            deleteHandler(environmentId, artifactId, expectedVersion)
        override suspend fun restoreArtifactVersion(
            environmentId: String,
            artifactId: String,
            version: Int,
            expectedVersion: Int,
        ) = restoreHandler(environmentId, artifactId, version, expectedVersion)
    }

    private fun record(
        id: String = "art_1",
        title: String = "Report",
        latestVersion: Int = 2,
        starred: Boolean = false,
        pinnedCount: Int? = null,
    ) = ArtifactRecord(
        artifactId = id,
        title = title,
        kind = "markdown",
        latestVersion = latestVersion,
        latestVersionId = "${id}_v$latestVersion",
        updatedAtMs = 100L,
        createdAtMs = 10L,
        starred = starred,
        versionCount = latestVersion,
        pinnedCount = pinnedCount,
    )

    private fun version(id: String = "art_1", n: Int, pinned: Boolean = false) = ArtifactVersionRecord(
        artifactId = id,
        version = n,
        versionId = "${id}_v$n",
        contentSha256 = "sha_$n",
        rawBytes = 12L,
        pinned = pinned,
        change = if (n == 1) "create" else "edit",
        createdAtMs = n * 10L,
    )

    @Before
    fun setUp() {
        ArtifactNoticeStore.clear()
        ArtifactCacheEpochStore.resetForTesting()
    }

    @After
    fun tearDown() {
        ArtifactNoticeStore.clear()
        ArtifactCacheEpochStore.resetForTesting()
    }

    @Test
    fun loadList_offlineAndOnlineAndStaleSequenceDropping() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val kv = MemoryKv()
        val cache = createArtifactCache(kv, "env-1")
        val host = FakeHost()
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
            clock = { 500L },
        )

        // Offline without cache -> error with empty message.
        controller.loadList(connected = false)
        advanceUntilIdle()
        assertEquals(ArtifactListState.Error(""), controller.uiState.value.list)

        // Stale sequence dropping: first request finishes after second.
        val first = CompletableDeferred<HostCallResult<ArtifactListRead>>()
        val second = CompletableDeferred<HostCallResult<ArtifactListRead>>()
        var callCount = 0
        host.listHandler = {
            callCount += 1
            if (callCount == 1) first.await() else second.await()
        }
        controller.loadList(connected = true)
        controller.loadList(connected = true)
        second.complete(HostCallResult.Success(ArtifactListRead(listOf(record("art_new")), complete = true)))
        advanceUntilIdle()
        first.complete(HostCallResult.Success(ArtifactListRead(listOf(record("art_stale")), complete = true)))
        advanceUntilIdle()

        val ready = controller.uiState.value.list as ArtifactListState.Ready
        assertEquals(listOf("art_new"), ready.records.map { it.artifactId })
        assertEquals(ArtifactSource.Live, ready.source)

        // Going offline still serves the cached copy.
        controller.loadList(connected = false)
        advanceUntilIdle()
        val cachedReady = controller.uiState.value.list as ArtifactListState.Ready
        assertEquals(listOf("art_new"), cachedReady.records.map { it.artifactId })
        assertEquals(ArtifactSource.Cached(500L), cachedReady.source)
    }

    @Test
    fun openArtifact_showsCachedFirstThenLive_andDropsStaleOpens() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1", "First")
        val r2 = record("art_2", "Second")
        val d1 = ArtifactDetail(r1, listOf(version("art_1", 2), version("art_1", 1)))
        val d2 = ArtifactDetail(r2, listOf(version("art_2", 2)))
        cache.writeDetail(d1, now = 100L)
        cache.writeText("art_1", "art_1_v2", "sha_2", "cached v2", now = 100L)

        val d1Deferred = CompletableDeferred<HostCallResult<ArtifactDetail>>()
        val host = FakeHost().apply {
            getHandler = { _, id ->
                if (id == "art_1") d1Deferred.await() else HostCallResult.Success(d2)
            }
            readTextHandler = { _, id, ver ->
                HostCallResult.Success(ArtifactText(if (id == "art_1") r1 else r2, version(id, ver), "live $id v$ver"))
            }
        }
        val changed = mutableListOf<ArtifactRecord>()
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
            onArtifactChange = { changed.add(it) },
            clock = { 200L },
        )

        // Open art_1 (stalls on live get), immediately open art_2.
        controller.openArtifact(r1, connected = true)
        controller.openArtifact(r2, connected = true)
        advanceUntilIdle()

        // Now complete stale art_1 response: must be ignored.
        d1Deferred.complete(HostCallResult.Success(d1))
        advanceUntilIdle()

        val viewer = controller.uiState.value.viewer
        assertNotNull(viewer)
        assertEquals("art_2", viewer!!.artifact.artifactId)
        assertEquals(ArtifactTextState.Ready("live art_2 v2", ArtifactSource.Live), viewer.text)
        assertEquals(listOf("art_2"), changed.map { it.artifactId })
    }

    @Test
    fun lateDeleteAnswerForAnEarlierArtifactKeepsTheCurrentArtifactsTextRead() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1", "First")
        val r2 = record("art_2", "Second")
        val d1 = ArtifactDetail(r1, listOf(version("art_1", 2), version("art_1", 1)))
        val d2 = ArtifactDetail(r2, listOf(version("art_2", 2)))
        val deleteAnswer = CompletableDeferred<HostCallResult<ArtifactDeleted>>()
        val secondText = CompletableDeferred<HostCallResult<ArtifactText>>()
        val host = FakeHost().apply {
            listHandler = { HostCallResult.Success(ArtifactListRead(listOf(r1, r2), complete = true)) }
            getHandler = { _, id -> HostCallResult.Success(if (id == "art_1") d1 else d2) }
            readTextHandler = { _, id, ver ->
                if (id == "art_1") {
                    HostCallResult.Success(ArtifactText(r1, version(id, ver), "live art_1"))
                } else {
                    secondText.await()
                }
            }
            deleteHandler = { _, _, _ -> deleteAnswer.await() }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
            clock = { 200L },
        )
        controller.loadList(connected = true)
        advanceUntilIdle()
        controller.openArtifact(r1, connected = true)
        advanceUntilIdle()
        var deleted = false
        controller.performDelete(onDeleted = { deleted = true })
        advanceUntilIdle()
        // The person opens art_2 while art_1's delete is in flight; art_2's text read is pending.
        controller.openArtifact(r2, connected = true)
        advanceUntilIdle()
        deleteAnswer.complete(HostCallResult.Success(ArtifactDeleted(r1, replayed = false)))
        advanceUntilIdle()
        secondText.complete(HostCallResult.Success(ArtifactText(r2, version("art_2", 2), "live art_2 v2")))
        advanceUntilIdle()

        val viewer = controller.uiState.value.viewer
        assertEquals("art_2", viewer?.artifact?.artifactId)
        assertEquals(ArtifactTextState.Ready("live art_2 v2", ArtifactSource.Live), viewer?.text)
        assertFalse(deleted)
        assertEquals("Artifact deleted", ArtifactNoticeStore.message.value)
        // art_2's actions stay usable and the deleted art_1 leaves the list.
        assertFalse(controller.uiState.value.actionBusy)
        val list = controller.uiState.value.list as ArtifactListState.Ready
        assertEquals(listOf("art_2"), list.records.map { it.artifactId })
    }

    @Test
    fun lateRenameAnswerForAnEarlierArtifactLeavesTheCurrentArtifactsRenameAlone() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1", "First")
        val r2 = record("art_2", "Second")
        val d1 = ArtifactDetail(r1, listOf(version("art_1", 2), version("art_1", 1)))
        val d2 = ArtifactDetail(r2, listOf(version("art_2", 2)))
        val firstRename = CompletableDeferred<HostCallResult<ArtifactDetail>>()
        val secondRename = CompletableDeferred<HostCallResult<ArtifactDetail>>()
        val host = FakeHost().apply {
            getHandler = { _, id -> HostCallResult.Success(if (id == "art_1") d1 else d2) }
            readTextHandler = { _, id, ver ->
                HostCallResult.Success(ArtifactText(if (id == "art_1") r1 else r2, version(id, ver), "live $id"))
            }
            renameHandler = { _, id, _ -> if (id == "art_1") firstRename.await() else secondRename.await() }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
            clock = { 200L },
        )
        controller.openArtifact(r1, connected = true)
        advanceUntilIdle()
        controller.openRename()
        controller.setRenameValue("First renamed")
        controller.performRename()
        advanceUntilIdle()
        controller.openArtifact(r2, connected = true)
        advanceUntilIdle()
        controller.openRename()
        controller.setRenameValue("Second renamed")
        controller.performRename()
        advanceUntilIdle()

        // art_1's answer arrives first, as a failure: art_2's rename stays busy and open, with no error.
        firstRename.complete(HostCallResult.Failure(HostCallError(code = "conflict", message = "First failed.")))
        advanceUntilIdle()
        assertTrue(controller.uiState.value.actionBusy)
        assertTrue(controller.uiState.value.renameOpen)
        assertNull(controller.uiState.value.actionError)

        secondRename.complete(HostCallResult.Success(d2.copy(artifact = r2.copy(title = "Second renamed"))))
        advanceUntilIdle()
        assertFalse(controller.uiState.value.actionBusy)
        assertFalse(controller.uiState.value.renameOpen)
        assertEquals("Second renamed", controller.uiState.value.viewer?.artifact?.title)
    }

    @Test
    fun stopOnDenial_clearsCacheAndDropsViewer() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        var cleared = false
        val cache = createArtifactCache(MemoryKv(), "env-1", onClear = { cleared = true })
        cache.writeList(listOf(record("art_1")), now = 10L, complete = true)
        val host = FakeHost().apply {
            getHandler = { _, _ -> HostCallResult.Failure(HostCallError(code = "permission_denied")) }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
        )

        controller.openArtifact(record("art_1"), connected = true)
        advanceUntilIdle()

        assertTrue(cleared)
        assertTrue(controller.uiState.value.denied)
        assertNull(controller.uiState.value.viewer)
        assertNull(controller.uiState.value.sheet)
        assertEquals(ArtifactListState.Error(""), controller.uiState.value.list)
    }

    @Test
    fun stopOnMissing_removesArtifactFromCacheAndList() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1")
        val r2 = record("art_2")
        cache.writeList(listOf(r1, r2), now = 10L, complete = true)
        val host = FakeHost().apply {
            listHandler = { HostCallResult.Success(ArtifactListRead(listOf(r1, r2), complete = true)) }
            getHandler = { _, _ -> HostCallResult.Failure(HostCallError(code = "artifact_not_found")) }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
        )
        controller.loadList(connected = true)
        advanceUntilIdle()
        controller.openArtifact(r1, connected = true)
        advanceUntilIdle()

        assertNull(controller.uiState.value.viewer)
        val ready = controller.uiState.value.list as ArtifactListState.Ready
        assertEquals(listOf("art_2"), ready.records.map { it.artifactId })
        assertEquals(listOf("art_2"), cache.readList()?.value?.map { it.artifactId })
    }

    @Test
    fun togglePin_updatesCacheAndHandlesPinLimitError() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1")
        val v1 = version("art_1", 1, pinned = false)
        val v2 = version("art_1", 2, pinned = false)
        val detail = ArtifactDetail(r1, listOf(v2, v1))
        val pinnedDetail = ArtifactDetail(r1.copy(pinnedCount = 1), listOf(v2.copy(pinned = true), v1))
        val host = FakeHost().apply {
            getHandler = { _, _ -> HostCallResult.Success(detail) }
            readTextHandler = { _, _, ver -> HostCallResult.Success(ArtifactText(r1, version("art_1", ver), "body")) }
            setPinnedHandler = { _, _, ver, pinned ->
                if (ver == 2 && pinned) HostCallResult.Success(pinnedDetail)
                else HostCallResult.Failure(HostCallError(code = "pinned_version_limit_exceeded"))
            }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
        )
        controller.openArtifact(r1, connected = true)
        advanceUntilIdle()

        controller.togglePin(version = 2, pinned = true)
        advanceUntilIdle()
        assertTrue(controller.uiState.value.pinnedIds.contains("art_1"))
        assertTrue(controller.uiState.value.viewer!!.detail!!.versions.first { it.version == 2 }.pinned)

        controller.togglePin(version = 1, pinned = true)
        advanceUntilIdle()
        assertEquals(
            "This artifact already has 25 pinned versions. Unpin one first.",
            controller.uiState.value.viewer!!.pinMessage,
        )
    }

    @Test
    fun renameStarDeleteAndRestore_followRnBehaviorAndConflictCopy() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1", "Original", latestVersion = 2, starred = false)
        val d1 = ArtifactDetail(r1, listOf(version("art_1", 2), version("art_1", 1)))
        val renamedRecord = r1.copy(title = "Renamed")
        val starredRecord = renamedRecord.copy(starred = true)
        val restoredVersion = version("art_1", 3)
        val restoredRecord = starredRecord.copy(latestVersion = 3, latestVersionId = "art_1_v3", versionCount = 3)
        val restoredDetail = ArtifactDetail(restoredRecord, listOf(restoredVersion, version("art_1", 2), version("art_1", 1)))

        var currentDetail = d1
        var conflictRestore = true
        val host = FakeHost().apply {
            listHandler = { HostCallResult.Success(ArtifactListRead(listOf(r1), complete = true)) }
            getHandler = { _, _ -> HostCallResult.Success(currentDetail) }
            readTextHandler = { _, _, ver ->
                HostCallResult.Success(ArtifactText(currentDetail.artifact, version("art_1", ver), "v$ver text"))
            }
            renameHandler = { _, _, title ->
                currentDetail = currentDetail.copy(artifact = currentDetail.artifact.copy(title = title))
                HostCallResult.Success(currentDetail)
            }
            setStarredHandler = { _, _, starred ->
                currentDetail = currentDetail.copy(artifact = currentDetail.artifact.copy(starred = starred))
                HostCallResult.Success(currentDetail)
            }
            restoreHandler = { _, _, _, _ ->
                if (conflictRestore) {
                    HostCallResult.Failure(HostCallError(code = "version_conflict"))
                } else {
                    currentDetail = restoredDetail
                    HostCallResult.Success(ArtifactWrite(restoredRecord, restoredVersion, replayed = false))
                }
            }
            deleteHandler = { _, _, _ ->
                HostCallResult.Success(ArtifactDeleted(currentDetail.artifact, replayed = false))
            }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
        )
        controller.loadList(connected = true)
        controller.openArtifact(r1, connected = true)
        advanceUntilIdle()

        // Invalid rename sets renameError without calling host.
        controller.openRename()
        controller.setRenameValue("   ")
        controller.performRename()
        advanceUntilIdle()
        assertTrue(controller.uiState.value.renameError)
        assertTrue(controller.uiState.value.renameOpen)

        // Valid rename updates viewer & closes rename editor.
        controller.setRenameValue("Renamed")
        controller.performRename()
        advanceUntilIdle()
        assertFalse(controller.uiState.value.renameOpen)
        assertEquals("Renamed", controller.uiState.value.viewer!!.artifact.title)

        // Star toggles starred.
        controller.performStar()
        advanceUntilIdle()
        assertTrue(controller.uiState.value.viewer!!.artifact.starred)

        // Restore with version_conflict shows exact RN message.
        controller.performRestore(version = 1, connected = true)
        advanceUntilIdle()
        assertEquals("This artifact changed. Refresh and try again.", controller.uiState.value.actionError)

        // Restore success updates to v3 and reads v3 text.
        conflictRestore = false
        controller.performRestore(version = 1, connected = true)
        advanceUntilIdle()
        assertNull(controller.uiState.value.actionError)
        assertEquals(3, controller.uiState.value.viewer!!.version)
        assertEquals(ArtifactTextState.Ready("v3 text", ArtifactSource.Live), controller.uiState.value.viewer!!.text)

        // Delete sets "Artifact deleted" notice and invokes onDeleted.
        var deletedCalled = false
        controller.performDelete(onDeleted = { deletedCalled = true })
        advanceUntilIdle()
        assertTrue(deletedCalled)
        assertEquals("Artifact deleted", ArtifactNoticeStore.message.value)
        assertNull(controller.uiState.value.viewer)
        assertEquals(emptyList<ArtifactRecord>(), (controller.uiState.value.list as ArtifactListState.Ready).records)
    }

    @Test
    fun artifactNoticeStore_and_cacheEpochStore_updateAndResetCleanly() {
        assertNull(ArtifactNoticeStore.message.value)
        ArtifactNoticeStore.setNotice("Artifact deleted")
        assertEquals("Artifact deleted", ArtifactNoticeStore.message.value)
        ArtifactNoticeStore.clear()
        assertNull(ArtifactNoticeStore.message.value)

        assertEquals(0, ArtifactCacheEpochStore.currentEpoch("env-x"))
        ArtifactCacheEpochStore.bump("env-x")
        assertEquals(1, ArtifactCacheEpochStore.currentEpoch("env-x"))
        assertEquals(0, ArtifactCacheEpochStore.currentEpoch("env-y"))
    }

    @Test
    fun readTextFailure_fallsBackToCachedTextOrUnavailableMessage() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cache = createArtifactCache(MemoryKv(), "env-1")
        val r1 = record("art_1", "Doc", latestVersion = 2)
        val d1 = ArtifactDetail(r1, listOf(version("art_1", 2), version("art_1", 1)))
        cache.writeDetail(d1, now = 50L)
        cache.writeText("art_1", "art_1_v2", "sha_2", "cached v2 body", now = 50L)

        val host = FakeHost().apply {
            getHandler = { _, _ -> HostCallResult.Success(d1) }
            readTextHandler = { _, _, ver ->
                if (ver == 2) HostCallResult.Failure(HostCallError(code = "internal", message = "Temporary error"))
                else HostCallResult.Failure(HostCallError(code = "internal", message = "Missing on host"))
            }
        }
        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
        )

        // v2 has cached text -> falls back to Cached(50L).
        controller.openArtifact(r1, connected = true)
        advanceUntilIdle()
        assertEquals(
            ArtifactTextState.Ready("cached v2 body", ArtifactSource.Cached(50L)),
            controller.uiState.value.viewer!!.text,
        )

        // v1 has no cached text -> Unavailable with host message.
        controller.selectVersion(1, connected = true)
        advanceUntilIdle()
        assertEquals(
            ArtifactTextState.Unavailable("Missing on host"),
            controller.uiState.value.viewer!!.text,
        )
    }
}
