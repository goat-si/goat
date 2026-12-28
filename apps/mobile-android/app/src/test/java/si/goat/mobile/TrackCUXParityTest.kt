package si.goat.mobile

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
import si.goat.mobile.core.rpc.FeedPlanStep
import si.goat.mobile.core.rpc.FeedPlanStepStatus
import si.goat.mobile.core.rpc.FeedRowFacts
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderApprovalOption
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.detail.ThreadAutoReviewDecision
import si.goat.mobile.features.threads.detail.ThreadTaskStatus
import si.goat.mobile.features.threads.detail.hydrateTasksFromFacts
import si.goat.mobile.features.threads.detail.isCardAutoReviewActive
import si.goat.mobile.features.threads.detail.parseAutoReviewDecision
import si.goat.mobile.features.threads.detail.selectLatestTodoItem
import si.goat.mobile.features.threads.resolveApprovalPresentation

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
        assertFalse(isCardAutoReviewActive(JSONObject().put("runtimeMode", "auto").put("engine", JSONObject().put("providerInstanceId", "muse"))))
        assertFalse(isCardAutoReviewActive(JSONObject().put("runtimeMode", "auto").put("engine", JSONObject().put("providerInstanceId", "pi"))))
        assertTrue(isCardAutoReviewActive(JSONObject().put("runtimeMode", "auto").put("engine", JSONObject().put("providerInstanceId", "codex"))))
        assertTrue(isCardAutoReviewActive(JSONObject().put("autoReview", true)))
        assertTrue(isCardAutoReviewActive(JSONObject().put("approvalsReviewer", "auto_review")))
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
