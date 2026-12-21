package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLineCounts
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.detail.DiffLineKind
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffCache
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffExtractor
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffState
import si.goat.mobile.features.threads.detail.INLINE_DIFF_MAX_LINES
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.classifyDiffLines
import si.goat.mobile.features.threads.detail.inlineDiffLineColors
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17FileChangeInlineDiffTest {

    private fun expandAllRunFolds(controller: ThreadFeedController) {
        controller.uiState.value.rows
            .filterIsInstance<ThreadFeedRow.RunFold>()
            .filterNot { it.expanded }
            .forEach { controller.toggleRunFold(it.fold.runId) }
    }

    private fun parseItem(wire: JSONObject, runId: String? = "run-1") =
        LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = wire,
            seq = 12L,
            index = 0,
            timestampLabel = "now",
            runId = runId,
            tsMs = 1_700_000_000_000L,
            hostRequestIdByItemId = emptyMap(),
            runStartMsById = emptyMap(),
        )

    private fun remoteCatalog(
        peerId: String = "peer-mac",
        peerLabel: String = "MacBook Peer",
        hubId: String = "hub-studio",
    ): NewTaskCatalog = NewTaskCatalog(
        attached = true,
        environments = listOf(
            NewTaskEnvironment(
                environmentId = peerId,
                label = peerLabel,
                phase = NewTaskConnectionPhase.CONNECTED,
                fleet = NewTaskFleetMachine(
                    transportEnvironmentId = hubId,
                    status = NewTaskFleetStatus.ONLINE,
                ),
            ),
        ),
    )

    @Test
    fun fileChangeWithPatchOmittedParsesCountsAndRemainsExpandableWithoutFakeBody() {
        val wire = JSONObject()
            .put("id", "item-fc-1")
            .put("type", "file_change")
            .put("status", "completed")
            .put("fileName", "src/App.kt")
            .put("additions", 18)
            .put("deletions", 18)
            .put("patchOmitted", true)
            .put("diffStr", "summary-only-ignored-when-omitted")
            .put("changes", JSONArray().put(JSONObject().put("operation", "modify").put("path", "src/App.kt")))

        val parsed = parseItem(wire)
        assertNotNull(parsed)
        val source = ThreadFeedSourceResolver.resolve(null, listOf(parsed!!), isStreaming = false)
        val activity = source.entries
            .filterIsInstance<ThreadFeedSourceEntry.Activity>()
            .single()
            .activity

        assertEquals(ThreadFeedItemKind.FILE_CHANGE, activity.kind)
        assertEquals("src/App.kt", activity.label)
        assertEquals("item-fc-1", activity.resolvedTurnItemId)
        assertEquals(ThreadFeedLineCounts(18, 18), activity.lineCounts)
        assertNull("patchOmitted item must not treat diffStr or fileName as inlineDiff", activity.inlineDiff)
        assertTrue("patchOmitted flag must propagate to activity", activity.patchOmitted)
        assertTrue("patchOmitted file_change row must be expandable", activity.canExpand)
    }

    @Test
    fun inlinePatchDiffStrChangesDiffAndFailedErrorDetailFollowRnPriority() {
        // 1. patch beats diffStr and changes[].diff
        val withPatch = parseItem(
            JSONObject()
                .put("id", "fc-patch")
                .put("type", "file_change")
                .put("fileName", "src/A.kt")
                .put("patch", "@@ -1 +1 @@\n-old\n+fromPatch")
                .put("diffStr", "@@ -1 +1 @@\n-old\n+fromDiffStr"),
        )!!
        val actPatch = ThreadFeedSourceResolver.resolve(null, listOf(withPatch), false)
            .entries.filterIsInstance<ThreadFeedSourceEntry.Activity>().single().activity
        assertEquals("@@ -1 +1 @@\n-old\n+fromPatch", actPatch.inlineDiff)
        assertFalse(actPatch.patchOmitted)
        assertTrue(actPatch.canExpand)

        // 2. changes[].diff used when patch & diffStr absent and patchOmitted is false
        val withChangesDiff = parseItem(
            JSONObject()
                .put("id", "fc-changes")
                .put("type", "file_change")
                .put("fileName", "src/B.kt")
                .put(
                    "changes",
                    JSONArray().put(
                        JSONObject()
                            .put("operation", "modify")
                            .put("path", "src/B.kt")
                            .put("diff", "@@ -2 +2 @@\n-x\n+y"),
                    ),
                ),
        )!!
        val actChanges = ThreadFeedSourceResolver.resolve(null, listOf(withChangesDiff), false)
            .entries.filterIsInstance<ThreadFeedSourceEntry.Activity>().single().activity
        assertEquals("@@ -2 +2 @@\n-x\n+y", actChanges.inlineDiff)
        assertTrue(actChanges.canExpand)

        // 3. Empty non-omitted file_change is not falsely expandable
        val empty = parseItem(
            JSONObject()
                .put("id", "fc-empty")
                .put("type", "file_change")
                .put("fileName", "src/Empty.kt"),
        )!!
        val actEmpty = ThreadFeedSourceResolver.resolve(null, listOf(empty), false)
            .entries.filterIsInstance<ThreadFeedSourceEntry.Activity>().single().activity
        assertNull(actEmpty.inlineDiff)
        assertFalse(actEmpty.patchOmitted)
        assertFalse(actEmpty.canExpand)

        // 4. Failed file_change keeps diffStr as text error detail (not inline diff)
        val failed = parseItem(
            JSONObject()
                .put("id", "fc-fail")
                .put("type", "file_change")
                .put("status", "failed")
                .put("fileName", "src/Protected.kt")
                .put("diffStr", "Permission denied"),
        )!!
        val actFailed = ThreadFeedSourceResolver.resolve(null, listOf(failed), false)
            .entries.filterIsInstance<ThreadFeedSourceEntry.Activity>().single().activity
        assertTrue(actFailed.indicatesFailure)
        assertNull(actFailed.inlineDiff)
        assertFalse(actFailed.patchOmitted)
        assertEquals("Permission denied", actFailed.detail)
        assertTrue(actFailed.canExpand)
    }

    @Test
    fun expandingPatchOmittedRemoteFileChangeFetchesTurnItemWithRemoteMachine() = runTest(UnconfinedTestDispatcher()) {
        val parsed = parseItem(
            JSONObject()
                .put("id", "item-remote-1")
                .put("type", "file_change")
                .put("status", "completed")
                .put("fileName", "src/Remote.kt")
                .put("additions", 1)
                .put("deletions", 1)
                .put("patchOmitted", true),
            runId = "run-remote",
        )!!

        val base = PreviewGoatCoreClient()
        val scopedThreadId = "peer-mac::thr-remote-1"
        val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = scopedThreadId,
                title = "Remote thread",
                environmentName = "MacBook Peer",
                modelLabel = "Model",
                isStreaming = false,
                items = listOf(parsed),
            ),
        )
        val catalogFlow = MutableStateFlow(remoteCatalog())
        val recordedCalls = mutableListOf<Triple<String?, String, JSONObject>>()
        val patch = listOf(
            "diff --git a/src/Remote.kt b/src/Remote.kt",
            "--- a/src/Remote.kt",
            "+++ b/src/Remote.kt",
            "@@ -1,1 +1,1 @@",
            "-val old = 1",
            "+val next = 2",
        ).joinToString("\n")
        val client = object : GoatCoreClient by base, LiveViewHostRpc {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalogFlow
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                recordedCalls += Triple(environmentId, method, params)
                val response = JSONObject().put(
                    "turnItem",
                    JSONObject()
                        .put("id", "item-remote-1")
                        .put("type", "file_change")
                        .put("fileName", "src/Remote.kt")
                        .put("patch", patch),
                )
                return CoreValueResult.Success(response.toString())
            }
        }

        val controller = ThreadFeedController(scopedThreadId, client, backgroundScope)
        expandAllRunFolds(controller)
        val workRow = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkRow>().single()
        assertFalse(workRow.expanded)
        assertTrue(workRow.canExpand)

        controller.toggleWorkRow(workRow.activity.id, workRow.standInGroupId)

        assertEquals(1, recordedCalls.size)
        val (transportEnv, method, params) = recordedCalls.single()
        assertEquals("hub-studio", transportEnv)
        assertEquals("get_turn_item", method)
        assertEquals("thr-remote-1", params.optString("threadId"))
        assertEquals("item-remote-1", params.optString("itemId"))
        assertEquals("run-remote", params.optString("runId"))
        val machine = params.optJSONObject("machine")
        assertNotNull("Remote thread get_turn_item must include machine ref", machine)
        assertEquals("peer-mac", machine!!.optString("nodeId"))
        assertEquals("MacBook Peer", machine.optString("name"))

        val expandedRow = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkRow>().single()
        assertTrue(expandedRow.expanded)
        val loaded = expandedRow.inlineDiffState as? FileChangeInlineDiffState.Loaded
        assertNotNull("Expected Loaded inline diff state after get_turn_item", loaded)
        assertEquals("src/Remote.kt", loaded!!.displayPath)
        assertTrue(loaded.renderedLines.contains("+val next = 2"))
        assertTrue(loaded.renderedLines.contains("-val old = 1"))
        assertFalse(loaded.truncated)
    }

    @Test
    fun inMemoryCachePreventsDuplicateFetchOnReExpandAndDeduplicatesInFlight() = runTest(UnconfinedTestDispatcher()) {
        val parsed = parseItem(
            JSONObject()
                .put("id", "item-cache-1")
                .put("type", "file_change")
                .put("fileName", "src/Cached.kt")
                .put("patchOmitted", true),
        )!!
        val base = PreviewGoatCoreClient()
        val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot("env-1::thr-1", "Thread", "Host", "Model", false, listOf(parsed)),
        )
        val gate = CompletableDeferred<CoreValueResult<String>>()
        var callCount = 0
        val client = object : GoatCoreClient by base, LiveViewHostRpc {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                callCount++
                return gate.await()
            }
        }

        val controller = ThreadFeedController("env-1::thr-1", client, backgroundScope)
        expandAllRunFolds(controller)
        val row = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkRow>().single()

        // Expand starts in-flight fetch and shows Loading
        controller.toggleWorkRow(row.activity.id, row.standInGroupId)
        assertEquals(1, callCount)
        assertEquals(
            FileChangeInlineDiffState.Loading,
            controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkRow>().single().inlineDiffState,
        )

        // Collapse and re-expand while in-flight must NOT fire a duplicate RPC
        controller.toggleWorkRow(row.activity.id, row.standInGroupId)
        controller.toggleWorkRow(row.activity.id, row.standInGroupId)
        assertEquals(1, callCount)

        // Complete the fetch
        gate.complete(
            CoreValueResult.Success(
                JSONObject().put(
                    "turnItem",
                    JSONObject()
                        .put("id", "item-cache-1")
                        .put("type", "file_change")
                        .put("fileName", "src/Cached.kt")
                        .put("patch", "@@ -1 +1 @@\n-a\n+b"),
                ).toString(),
            ),
        )
        val loadedAfterFetch = controller.uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>().single().inlineDiffState as FileChangeInlineDiffState.Loaded
        assertTrue(loadedAfterFetch.renderedLines.contains("+b"))

        // Collapse and re-expand after completion serves from cache with zero additional RPCs
        controller.toggleWorkRow(row.activity.id, row.standInGroupId)
        controller.toggleWorkRow(row.activity.id, row.standInGroupId)
        assertEquals(1, callCount)
        assertEquals(
            loadedAfterFetch,
            controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkRow>().single().inlineDiffState,
        )
    }

    @Test
    fun inlinePatchExpandsWithoutCallingGetTurnItemAndErrorsCanBeRetried() = runTest(UnconfinedTestDispatcher()) {
        val inlineItem = parseItem(
            JSONObject()
                .put("id", "item-inline")
                .put("type", "file_change")
                .put("fileName", "src/Inline.kt")
                .put("patch", "@@ -1 +1 @@\n-old\n+inline"),
        )!!
        val omittedItem = parseItem(
            JSONObject()
                .put("id", "item-retry")
                .put("type", "file_change")
                .put("fileName", "src/Retry.kt")
                .put("patchOmitted", true),
        )!!
        val base = PreviewGoatCoreClient()
        val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot("env-1::thr-2", "Thread", "Host", "Model", false, listOf(omittedItem, inlineItem)),
        )
        var rpcCalls = 0
        val client = object : GoatCoreClient by base, LiveViewHostRpc {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                rpcCalls++
                return if (rpcCalls == 1) {
                    CoreValueResult.Failure("Temporary peer timeout")
                } else {
                    CoreValueResult.Success(
                        JSONObject().put(
                            "item",
                            JSONObject()
                                .put("type", "file_change")
                                .put("fileName", "src/Retry.kt")
                                .put("diffStr", "@@ -1 +1 @@\n-fail\n+recovered"),
                        ).toString(),
                    )
                }
            }
        }

        val controller = ThreadFeedController("env-1::thr-2", client, backgroundScope)
        expandAllRunFolds(controller)
        // Two file_change items form a WorkGroup; expand group first
        val group = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        controller.toggleWorkGroup(group.groupId)

        val rows = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkRow>()
        val inlineRow = rows.first { it.activity.resolvedTurnItemId == "item-inline" }
        val retryRow = rows.first { it.activity.resolvedTurnItemId == "item-retry" }

        // Expanding inline patch must NOT call get_turn_item
        controller.toggleWorkRow(inlineRow.activity.id, inlineRow.standInGroupId)
        assertEquals(0, rpcCalls)
        val inlineLoaded = controller.uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .first { it.activity.resolvedTurnItemId == "item-inline" }
            .inlineDiffState as FileChangeInlineDiffState.Loaded
        assertTrue(inlineLoaded.renderedLines.contains("+inline"))

        // Expanding omitted item fails first, then retry succeeds
        controller.toggleWorkRow(retryRow.activity.id, retryRow.standInGroupId)
        assertEquals(1, rpcCalls)
        val errorState = controller.uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .first { it.activity.resolvedTurnItemId == "item-retry" }
            .inlineDiffState as FileChangeInlineDiffState.Error
        assertEquals("Temporary peer timeout", errorState.message)

        controller.retryFileChangeDiff(retryRow.activity.id)
        assertEquals(2, rpcCalls)
        val recoveredState = controller.uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .first { it.activity.resolvedTurnItemId == "item-retry" }
            .inlineDiffState as FileChangeInlineDiffState.Loaded
        assertTrue(recoveredState.renderedLines.contains("+recovered"))
    }

    @Test
    fun extractFilePatchMatchesMultiFileGitPatchQuotedPathsAndPreservesTrailingContextSpace() {
        val multiPatch = listOf(
            "diff --git a/src/Other.kt b/src/Other.kt",
            "--- a/src/Other.kt",
            "+++ b/src/Other.kt",
            "@@ -1,1 +1,1 @@",
            "-val other = 1",
            "+val other = 2",
            "diff --git a/src/App.kt b/src/App.kt",
            "--- a/src/App.kt",
            "+++ b/src/App.kt",
            "@@ -1,2 +1,2 @@",
            "-val app = 1",
            "+val app = 2",
            " ",
            "diff --git \"a/docs/\\355\\225\\234\\tfile.md\" \"b/docs/\\355\\225\\234\\tfile.md\"",
            "--- \"a/docs/\\355\\225\\234\\tfile.md\"",
            "+++ \"b/docs/\\355\\225\\234\\tfile.md\"",
            "@@ -1 +1 @@",
            "-old",
            "+korean",
        ).joinToString("\n") + "\n"

        // Matches single file by absolute path inside workspaceRoot and preserves trailing single-space context line
        val appSection = FileChangeInlineDiffExtractor.extractFilePatch(
            patch = multiPatch,
            targetPaths = listOf("/repo/src/App.kt"),
            workspaceRoot = "/repo",
        )
        assertTrue(appSection.startsWith("diff --git a/src/App.kt b/src/App.kt"))
        assertFalse(appSection.contains("Other.kt"))
        assertTrue("Trailing blank context line ' ' must be preserved", appSection.endsWith("\n "))

        // Decodes git-quoted octal UTF-8 + tab path
        val quotedSection = FileChangeInlineDiffExtractor.extractFilePatch(
            patch = multiPatch,
            targetPaths = listOf("docs/한\tfile.md"),
        )
        assertTrue(quotedSection.contains("+korean"))
        assertFalse(quotedSection.contains("src/App.kt"))

        // Fallback to edit's own full patch when provider reports an unmatched path
        val fallback = FileChangeInlineDiffExtractor.extractFilePatch(
            patch = multiPatch,
            targetPaths = listOf("unmatched/weird.kt"),
        )
        assertTrue(fallback.contains("src/Other.kt"))
        assertTrue(fallback.contains("src/App.kt"))

        // Normalizes CRLF line endings from Windows remote peers cleanly
        val crlfPatch = "diff --git a/src/Win.kt b/src/Win.kt\r\n--- a/src/Win.kt\r\n+++ b/src/Win.kt\r\n@@ -1 +1 @@\r\n-a\r\n+b\r\n"
        val winLoaded = FileChangeInlineDiffExtractor.buildLoadedState(crlfPatch, listOf("src/Win.kt"))
            as FileChangeInlineDiffState.Loaded
        assertFalse(winLoaded.patch.contains('\r'))
        assertEquals(listOf(DiffLineKind.FILE_HEADER, DiffLineKind.FILE_HEADER, DiffLineKind.FILE_HEADER, DiffLineKind.HUNK_HEADER, DiffLineKind.REMOVED, DiffLineKind.ADDED), classifyDiffLines(winLoaded.renderedLines))
    }

    @Test
    fun inlineDiffMaxLinesGuardCapsRenderedLinesAndCacheEvictsLru() {
        assertEquals(400, INLINE_DIFF_MAX_LINES)
        val overCapPatch = buildString {
            appendLine("diff --git a/src/Big.kt b/src/Big.kt")
            appendLine("--- a/src/Big.kt")
            appendLine("+++ b/src/Big.kt")
            appendLine("@@ -1,1 +1,516 @@")
            repeat(516) { i -> appendLine("+val line$i = $i") }
        }
        val state = FileChangeInlineDiffExtractor.buildLoadedState(
            rawPatch = overCapPatch,
            targetPaths = listOf("src/Big.kt"),
            fallbackDisplayPath = "src/Big.kt",
        ) as FileChangeInlineDiffState.Loaded

        assertEquals(520, state.totalLines)
        assertTrue(state.truncated)
        assertEquals(INLINE_DIFF_MAX_LINES, state.renderedLines.size)
        assertEquals(516, FileChangeInlineDiffExtractor.inlineDiffLineCount(overCapPatch))

        // At-or-below cap is not truncated
        val smallPatch = "@@ -1 +1 @@\n-old\n+new"
        val smallState = FileChangeInlineDiffExtractor.buildLoadedState(smallPatch, listOf("src/Small.kt"))
            as FileChangeInlineDiffState.Loaded
        assertFalse(smallState.truncated)
        assertEquals(3, smallState.renderedLines.size)

        // Cache ignores Error states and bounds size via LRU
        val cache = FileChangeInlineDiffCache(maxEntries = 2)
        cache.put("err-1", FileChangeInlineDiffState.Error("boom"))
        assertNull(cache.get("err-1"))
        cache.put("a", smallState)
        cache.put("b", smallState)
        assertNotNull(cache.get("a")) // refresh 'a'
        cache.put("c", smallState) // evicts 'b'
        assertEquals(2, cache.size())
        assertNotNull(cache.get("a"))
        assertNull(cache.get("b"))
        assertNotNull(cache.get("c"))
    }

    @Test
    fun turnItemResponseUnwrapsAllWireEnvelopesAndChangesDiffFallback() {
        val nestedValueEnvelope = JSONObject().put(
            "value",
            JSONObject().put(
                "turnItem",
                JSONObject().put(
                    "body",
                    JSONObject()
                        .put("type", "file_change")
                        .put("fileName", "src/Wrapped.kt")
                        .put(
                            "changes",
                            JSONArray().put(
                                JSONObject()
                                    .put("operation", "modify")
                                    .put("path", "src/Wrapped.kt")
                                    .put("diff", "@@ -1 +1 @@\n-w1\n+w2"),
                            ),
                        ),
                ),
            ),
        )
        val extracted = FileChangeInlineDiffExtractor.extractFromTurnItemResponse(
            root = nestedValueEnvelope,
            targetPaths = listOf("src/Wrapped.kt"),
            fallbackDisplayPath = "src/Wrapped.kt",
        ) as FileChangeInlineDiffState.Loaded
        assertEquals("src/Wrapped.kt", extracted.displayPath)
        assertTrue(extracted.renderedLines.contains("+w2"))
    }

    @Test
    fun lightAndDarkDiffLineColorsUseDistinctSemanticTokens() {
        val sampleLines = listOf(
            "diff --git a/src/App.kt b/src/App.kt",
            "--- a/src/App.kt",
            "+++ b/src/App.kt",
            "@@ -1,2 +1,2 @@",
            "-val old = 1",
            "+val next = 2",
            " val keep = 3",
        )
        val kinds = classifyDiffLines(sampleLines)
        assertEquals(
            listOf(
                DiffLineKind.FILE_HEADER,
                DiffLineKind.FILE_HEADER,
                DiffLineKind.FILE_HEADER,
                DiffLineKind.HUNK_HEADER,
                DiffLineKind.REMOVED,
                DiffLineKind.ADDED,
                DiffLineKind.CONTEXT,
            ),
            kinds,
        )
        for (palette in listOf(GoatTokens.LightColors, GoatTokens.DarkColors)) {
            val addStyle = inlineDiffLineColors(DiffLineKind.ADDED, palette)
            val removeStyle = inlineDiffLineColors(DiffLineKind.REMOVED, palette)
            val hunkStyle = inlineDiffLineColors(DiffLineKind.HUNK_HEADER, palette)
            assertEquals(palette.diffAddForeground, addStyle.foreground)
            assertEquals(palette.diffAddSurface, addStyle.background)
            assertEquals(palette.diffRemoveForeground, removeStyle.foreground)
            assertEquals(palette.diffRemoveSurface, removeStyle.background)
            assertEquals(palette.diffHunkForeground, hunkStyle.foreground)
            assertEquals(palette.diffHunkSurface, hunkStyle.background)
            assertNotEquals(addStyle.foreground, removeStyle.foreground)
            assertNotEquals(addStyle.background, removeStyle.background)
        }
    }
}
