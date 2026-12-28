package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.FeedPlanStep
import si.goat.mobile.core.rpc.FeedPlanStepStatus
import si.goat.mobile.core.rpc.FeedRowFacts
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderApprovalOption
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.detail.CardAutoReviewFacts
import si.goat.mobile.features.threads.detail.ThreadAutoReviewDecision
import si.goat.mobile.features.threads.detail.ThreadTaskStatus
import si.goat.mobile.features.threads.detail.hydrateTasksFromFacts
import si.goat.mobile.features.threads.detail.isCardAutoReviewActive
import si.goat.mobile.features.threads.detail.parseAutoReviewDecision
import si.goat.mobile.features.threads.detail.selectLatestTodoItem
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class TrackCUXParityTest {

    @Test
    fun acceptAlwaysOfferedOnlyWhenHostAdvertisesAndStrippedForSingleCall() {
        val singleCall = PendingApproval(
            requestId = "req-single",
            kind = ProviderRequestKind.COMMAND,
            appName = "Run screen cell",
            detail = "click",
            reason = null,
            options = listOf(
                ProviderApprovalOption(ProviderApprovalDecision.ACCEPT, "Allow once"),
                ProviderApprovalOption(ProviderApprovalDecision.ACCEPT_ALWAYS, "Always allow"),
                ProviderApprovalOption(ProviderApprovalDecision.DECLINE, "Decline"),
            ),
            isSingleCall = true,
        )
        val presentedSingle = resolveApprovalPresentation(singleCall)
        assertEquals(
            listOf(ProviderApprovalDecision.ACCEPT, ProviderApprovalDecision.DECLINE),
            presentedSingle.options.map { it.decision },
        )

        val normal = singleCall.copy(requestId = "req-normal", isSingleCall = false)
        val presentedNormal = resolveApprovalPresentation(normal)
        assertEquals(
            listOf(
                ProviderApprovalDecision.ACCEPT,
                ProviderApprovalDecision.ACCEPT_ALWAYS,
                ProviderApprovalDecision.DECLINE,
            ),
            presentedNormal.options.map { it.decision },
        )

        val wireSnake = JSONObject().put("requestKind", "command").put(
            "options",
            JSONArray()
                .put(JSONObject().put("decision", "accept").put("label", "Allow once"))
                .put(JSONObject().put("decision", "accept_always").put("label", "Always allow"))
                .put(JSONObject().put("decision", "decline").put("label", "Decline")),
        )
        val parsed = wireSnake.approvalDetails("req-snake", "git status")
        assertEquals(
            listOf(
                ProviderApprovalDecision.ACCEPT,
                ProviderApprovalDecision.ACCEPT_ALWAYS,
                ProviderApprovalDecision.DECLINE,
            ),
            parsed.options.orEmpty().map { it.decision },
        )
    }

    @Test
    fun autoReviewDecisionAndCardFlagAreSilentByDefault() {
        val approved = JSONObject().put(
            "nativeItemRef",
            JSONObject().put("driver", "antigravity").put("autoReview", "approved"),
        )
        val escalated = JSONObject().put(
            "nativeItemRef",
            JSONObject().put("driver", "codex").put("autoReview", "escalated"),
        )
        val denied = JSONObject().put(
            "nativeItemRef",
            JSONObject().put("driver", "antigravity").put("autoReview", "denied"),
        )
        val invalid = JSONObject().put(
            "nativeItemRef",
            JSONObject().put("driver", "antigravity").put("autoReview", "auto_approve"),
        )

        assertEquals(ThreadAutoReviewDecision.APPROVED, parseAutoReviewDecision(approved))
        assertEquals(ThreadAutoReviewDecision.ESCALATED, parseAutoReviewDecision(escalated))
        assertEquals(ThreadAutoReviewDecision.DENIED, parseAutoReviewDecision(denied))
        assertNull(parseAutoReviewDecision(invalid))
        assertNull(parseAutoReviewDecision(JSONObject()))

        assertFalse(isCardAutoReviewActive(JSONObject().put("runtimeMode", "full-access")))
        assertFalse(isCardAutoReviewActive(JSONObject().put("autoReview", false)))
        // Native UI audit P1 regression: resolve by driver (provider list > engineRef.driver), NEVER providerInstanceId substring
        val workCodex = JSONObject()
            .put("id", "t-work-codex")
            .put("engine", JSONObject().put("providerInstanceId", "work").put("runtimeMode", "auto"))
            .put("engineRef", JSONObject().put("driver", "codex").put("id", "s1"))
        val workAntigravity = JSONObject()
            .put("id", "t-work-ag")
            .put("engine", JSONObject().put("providerInstanceId", "work").put("runtimeMode", "auto"))
            .put("engineRef", JSONObject().put("driver", "antigravity").put("id", "s2"))
        val codexLabPi = JSONObject()
            .put("id", "t-codex-lab-pi")
            .put("engine", JSONObject().put("providerInstanceId", "codex-lab").put("runtimeMode", "auto"))
            .put("engineRef", JSONObject().put("driver", "pi").put("id", "s3"))
        val unknownDriver = JSONObject()
            .put("id", "t-unknown")
            .put("engine", JSONObject().put("providerInstanceId", "codex-custom").put("runtimeMode", "auto"))

        assertTrue(isCardAutoReviewActive(workCodex))
        assertFalse(isCardAutoReviewActive(workAntigravity))
        assertFalse(isCardAutoReviewActive(codexLabPi))
        assertFalse(isCardAutoReviewActive(unknownDriver))
        // Provider-list resolvedDriver takes priority over engineRef.driver
        assertTrue(isCardAutoReviewActive(codexLabPi, resolvedDriver = "codex"))
        assertFalse(isCardAutoReviewActive(workCodex, resolvedDriver = "antigravity"))
        // Explicit host signals always win
        assertTrue(isCardAutoReviewActive(JSONObject().put("autoReview", true)))
        assertTrue(isCardAutoReviewActive(JSONObject().put("approvalsReviewer", "auto_review")))

        // End-to-end thread list + header (`ThreadSummary.autoReviewActive`) via provider catalog & card parser
        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_000L }
        catalog.handleProvidersFrame(
            "env-1",
            JSONObject().put(
                "providers",
                JSONArray()
                    .put(JSONObject().put("instanceId", "work").put("driver", "codex"))
                    .put(JSONObject().put("instanceId", "work-ag").put("driver", "antigravity"))
                    .put(JSONObject().put("instanceId", "codex-lab").put("driver", "pi")),
            ),
        )
        fun parseSummary(card: JSONObject, env: String = "env-1") =
            LiveThreadCardParser.parseThreadCard(env, "Hub", emptyMap(), card, 1_000L, emptyMap(), catalog::providerDriversFor)!!.first

        assertTrue(parseSummary(JSONObject().put("id", "c1").put("engine", JSONObject().put("providerInstanceId", "work").put("runtimeMode", "auto"))).autoReviewActive)
        assertFalse(parseSummary(JSONObject().put("id", "c2").put("engine", JSONObject().put("providerInstanceId", "work-ag").put("runtimeMode", "auto"))).autoReviewActive)
        assertFalse(parseSummary(JSONObject().put("id", "c3").put("engine", JSONObject().put("providerInstanceId", "codex-lab").put("runtimeMode", "auto")).put("engineRef", JSONObject().put("driver", "pi"))).autoReviewActive)
        assertFalse(parseSummary(JSONObject().put("id", "c4").put("engine", JSONObject().put("providerInstanceId", "codex-unknown").put("runtimeMode", "auto"))).autoReviewActive)
        assertTrue(parseSummary(JSONObject().put("id", "c5").put("engine", JSONObject().put("providerInstanceId", "unlisted").put("runtimeMode", "auto")).put("engineRef", JSONObject().put("driver", "codex"))).autoReviewActive)

        // Late providers arrival updates cached ThreadSummary (used by both list row and ThreadRouteHeader)
        val lateCard = JSONObject().put("id", "c-late").put("engine", JSONObject().put("providerInstanceId", "late-work").put("runtimeMode", "auto"))
        val beforeProviders = parseSummary(lateCard, env = "env-2")
        assertFalse(beforeProviders.autoReviewActive)
        val cardsByEnv = mapOf("env-2" to linkedMapOf(beforeProviders.id to beforeProviders))
        val factsByEnv = mapOf("env-2" to mapOf(beforeProviders.id to CardAutoReviewFacts.from(lateCard)))
        catalog.handleProvidersFrame("env-2", JSONObject().put("providers", JSONArray().put(JSONObject().put("instanceId", "late-work").put("driver", "codex"))))
        assertTrue(LiveThreadCardParser.refreshAutoReview(cardsByEnv, factsByEnv, "env-2", catalog.providerDriversFor("env-2")) {})
        assertTrue(cardsByEnv["env-2"]!![beforeProviders.id]!!.autoReviewActive)
    }

    @Test
    fun directAndHubBucketsKeepAutoReviewFactsIsolatedAcrossOrdersModesAndRemoval() {
        fun makeCard(threadId: String, runtimeMode: String, relayedFrom: String? = null): JSONObject =
            JSONObject()
                .put("id", threadId)
                .put("title", threadId)
                .put("updatedAt", "2026-12-29T05:00:00Z")
                .put("engine", JSONObject().put("providerInstanceId", "work").put("runtimeMode", runtimeMode))
                .apply {
                    if (relayedFrom != null) {
                        put("machine", JSONObject().put("nodeId", relayedFrom).put("name", "Direct Mac"))
                    }
                }

        fun emptyWorkspace() = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-direct", "Direct Mac", "LAN"),
            activeEnvironmentName = "Direct Mac",
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = emptyList(),
        )

        fun runScenario(
            directFirst: Boolean,
            directMode: String,
            hubMode: String,
            expectedWithDirect: Boolean,
            expectedAfterDirectCleared: Boolean,
        ) {
            val catalog = LiveGoatCoreClientUsageAndCatalog { 1_797_844_000_000L }
            val workspaceFlow = MutableStateFlow(emptyWorkspace())
            val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
            val store = LiveGoatCoreClientCardsStore(
                workspaceFlow = workspaceFlow,
                threadFlows = threadFlows,
                streamingDeltaFlows = ConcurrentHashMap(),
                latestSeqByThread = ConcurrentHashMap(),
                threadModels = LiveThreadModels(catalog = catalog, threads = threadFlows),
                onFleetUpdated = {},
                onCardsCaughtUpProvider = { null },
                onCardsCursorUpdatedProvider = { null },
                providerDriversProvider = catalog::providerDriversFor,
                clockMs = { 1_797_844_000_000L },
                coalesceScope = null,
                cardsPublishDebounceMs = 0L,
                coalesceYieldOnly = true,
            )
            val scopedId = HostScopedThreadId.format("env-direct", "t-1")
            val directCard = makeCard("t-1", directMode)
            val hubCard = makeCard("t-1", hubMode, relayedFrom = "env-direct")
            if (directFirst) {
                store.upsertCards("env-direct", listOf(directCard))
                store.upsertCards("env-hub", listOf(hubCard))
            } else {
                store.upsertCards("env-hub", listOf(hubCard))
                store.upsertCards("env-direct", listOf(directCard))
            }
            // Providers frame arrives after both cards
            catalog.handleProvidersFrame(
                "env-direct",
                JSONObject().put("providers", JSONArray().put(JSONObject().put("instanceId", "work").put("driver", "codex"))),
            )
            store.onProvidersUpdated("env-direct")
            val visibleWithDirect = workspaceFlow.value.threads.single { it.id == scopedId }
            assertEquals(
                "directFirst=$directFirst direct=$directMode hub=$hubMode",
                expectedWithDirect,
                visibleWithDirect.autoReviewActive,
            )

            // Direct bucket cleared -> falls back to hub bucket's own facts
            store.clearEnvironment("env-direct")
            store.flushCardsNow(forceIfDirtyOnly = false)
            val visibleAfterFallback = workspaceFlow.value.threads.single { it.id == scopedId }
            assertEquals(
                "fallback directFirst=$directFirst direct=$directMode hub=$hubMode",
                expectedAfterDirectCleared,
                visibleAfterFallback.autoReviewActive,
            )
        }

        // All 4 combinations of arrival order x mode:
        runScenario(directFirst = true, directMode = "full-access", hubMode = "auto", expectedWithDirect = false, expectedAfterDirectCleared = true)
        runScenario(directFirst = true, directMode = "auto", hubMode = "full-access", expectedWithDirect = true, expectedAfterDirectCleared = false)
        runScenario(directFirst = false, directMode = "full-access", hubMode = "auto", expectedWithDirect = false, expectedAfterDirectCleared = true)
        runScenario(directFirst = false, directMode = "auto", hubMode = "full-access", expectedWithDirect = true, expectedAfterDirectCleared = false)

        // Hub remote cards_reset clears hub facts without disturbing direct bucket facts
        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_797_844_000_000L }
        val workspaceFlow = MutableStateFlow(emptyWorkspace())
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val store = LiveGoatCoreClientCardsStore(
            workspaceFlow = workspaceFlow,
            threadFlows = threadFlows,
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            threadModels = LiveThreadModels(catalog = catalog, threads = threadFlows),
            onFleetUpdated = {},
            onCardsCaughtUpProvider = { null },
            onCardsCursorUpdatedProvider = { null },
            providerDriversProvider = catalog::providerDriversFor,
            clockMs = { 1_797_844_000_000L },
            coalesceScope = null,
            cardsPublishDebounceMs = 0L,
            coalesceYieldOnly = true,
        )
        val scopedId = HostScopedThreadId.format("env-direct", "t-reset")
        store.upsertCards("env-direct", listOf(makeCard("t-reset", "auto")))
        store.upsertCards("env-hub", listOf(makeCard("t-reset", "full-access", relayedFrom = "env-direct")))
        store.handleCardsReset("env-hub", JSONObject().put("machine", JSONObject().put("nodeId", "env-direct")), keepsRows = false)
        catalog.handleProvidersFrame(
            "env-direct",
            JSONObject().put("providers", JSONArray().put(JSONObject().put("instanceId", "work").put("driver", "codex"))),
        )
        store.onProvidersUpdated("env-direct")
        assertTrue(workspaceFlow.value.threads.single { it.id == scopedId }.autoReviewActive)
    }

    @Test
    fun todoListPersistsInFactsStoreAndOlderPageDoesNotOverwriteNewer() {
        FeedRowFactsStore.clearForTests()
        val newerLine = JSONObject()
            .put("seq", 10L)
            .put("type", "item.completed")
            .put("runId", "run-1")
            .put(
                "item",
                JSONObject()
                    .put("id", "todo-1")
                    .put("type", "todo_list")
                    .put("explanation", "Updated plan")
                    .put(
                        "steps",
                        JSONArray()
                            .put(JSONObject().put("id", "s1").put("text", "Step 1").put("status", "completed"))
                            .put(JSONObject().put("id", "s2").put("text", "Step 2").put("status", "in_progress")),
                    ),
            )
        val olderLine = JSONObject()
            .put("seq", 4L)
            .put("type", "item.completed")
            .put("runId", "run-1")
            .put(
                "item",
                JSONObject()
                    .put("id", "todo-1")
                    .put("type", "todo_list")
                    .put(
                        "steps",
                        JSONArray()
                            .put(JSONObject().put("id", "s1").put("text", "Stale step").put("status", "pending")),
                    ),
            )

        val newerItem = LiveGoatCoreClientFeedParser.parseLogLine(newerLine, 0)!!
        val factsAfterNewer = FeedRowFactsStore.of("todo-1")
        assertEquals(
            listOf(
                FeedPlanStep("Step 1", FeedPlanStepStatus.COMPLETED),
                FeedPlanStep("Step 2", FeedPlanStepStatus.RUNNING),
            ),
            factsAfterNewer?.planSteps,
        )

        val items = mutableListOf(newerItem)
        val olderItem = LiveGoatCoreClientFeedParser.parseLogLine(olderLine, 0)!!
        // Merging an older page (`prepend = true`) must NOT overwrite the newer todo_list item!
        LiveGoatCoreClientFeedParser.insertOrDeduplicateDecisionItem(olderItem, items, prepend = true)
        assertEquals(1, items.size)
        assertEquals("Updated plan", items.single().toolCall?.summary)
        // FactsStore also keeps the newer steps (seq 10 > seq 4)
        assertEquals(2, FeedRowFactsStore.of("todo-1")?.planSteps?.size)

        // Two distinct todo_list items in newest-first snapshot order: controller must pick the newest (firstOrNull)
        val secondTodoLine = JSONObject()
            .put("seq", 14L)
            .put("type", "item.completed")
            .put("runId", "run-1")
            .put(
                "item",
                JSONObject()
                    .put("id", "todo-2")
                    .put("type", "todo_list")
                    .put(
                        "steps",
                        JSONArray().put(JSONObject().put("id", "s3").put("text", "Newest checklist step").put("status", "running")),
                    ),
            )
        val newestItem = LiveGoatCoreClientFeedParser.parseLogLine(secondTodoLine, 0)!!
        val newestFirstSnapshot = listOf(newestItem, newerItem)
        val picked = selectLatestTodoItem(newestFirstSnapshot)
        assertEquals("todo-2", picked?.id)
        val hydrated = hydrateTasksFromFacts(picked!!.id, picked.runId)
        assertEquals(listOf("Newest checklist step"), hydrated?.steps?.map { it.text })
        assertEquals(listOf(ThreadTaskStatus.RUNNING), hydrated?.steps?.map { it.status })
    }

    @Test
    fun feedRowFactsClearsRetryingAndEmptyWhilePreservingAutoReview() {
        FeedRowFactsStore.clearForTests()
        FeedRowFactsStore.record(FeedRowFacts("err-1", isRetrying = true))
        assertTrue(FeedRowFactsStore.of("err-1")?.isRetrying == true)
        FeedRowFactsStore.record(FeedRowFacts("err-1", isRetrying = false))
        assertNull("Empty replacement clears item record", FeedRowFactsStore.of("err-1"))

        FeedRowFactsStore.recordAutoReview("cmd-1", ThreadAutoReviewDecision.APPROVED)
        assertEquals(ThreadAutoReviewDecision.APPROVED, FeedRowFactsStore.of("cmd-1")?.autoReview)
    }

    @Test
    fun parseThreadPageHydratesTodoListFromRustMetadata() {
        FeedRowFactsStore.clearForTests()
        val previous = LiveGoatCoreClientFeedParser.projectThreadPageOverride
        try {
            LiveGoatCoreClientFeedParser.projectThreadPageOverride = { _, _ ->
                JSONObject()
                    .put(
                        "metadata",
                        JSONObject().put(
                            "todoList",
                            JSONObject()
                                .put("itemId", "todo-rust-1")
                                .put("seq", 30L)
                                .put("explanation", "Projected by Rust core")
                                .put(
                                    "steps",
                                    JSONArray().put(JSONObject().put("id", "s1").put("text", "Rust step").put("status", "completed")),
                                ),
                        ),
                    )
                    .put("cursors", JSONObject().put("maxSeq", 30L).put("minSeq", 1L))
                    .put("hasMore", false)
                    .toString()
            }
            LiveGoatCoreClientFeedParser.parseThreadPage(JSONObject().put("lines", JSONArray()).toString())
            val facts = FeedRowFactsStore.of("todo-rust-1")
            assertEquals(listOf(FeedPlanStep("Rust step", FeedPlanStepStatus.COMPLETED)), facts?.planSteps)
            assertEquals("Projected by Rust core", facts?.planExplanation)
        } finally {
            LiveGoatCoreClientFeedParser.projectThreadPageOverride = previous
        }
    }
}
