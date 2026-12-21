package si.goat.mobile

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.time.Duration
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadAutomationMessageRow
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadHumanHandoffCard
import si.goat.mobile.features.threads.detail.ThreadPendingHandoffRequest
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest
import si.goat.mobile.features.threads.detail.ThreadProposedPlanCard
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.ThreadSecretRequestCard
import si.goat.mobile.features.threads.detail.ThreadUsageLimitRecoveryCard
import si.goat.mobile.features.threads.detail.ThreadUsageLimitRecoveryModel
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.WorktreeSetupCard
import si.goat.mobile.features.threads.detail.WorktreeSetupPhase
import si.goat.mobile.features.threads.detail.WorktreeSetupSnapshot
import si.goat.mobile.features.threads.detail.WorktreeSetupStage
import si.goat.mobile.features.threads.detail.WorktreeSetupStageId
import si.goat.mobile.features.threads.detail.WorktreeSetupStageStatus
import si.goat.mobile.features.threads.detail.cancelWorktreeSetupRpc
import si.goat.mobile.features.threads.detail.encodeSecretAnswerJson
import si.goat.mobile.features.threads.detail.extractProposedPlanTitle
import si.goat.mobile.features.threads.detail.isAutomationFeedItem
import si.goat.mobile.features.threads.detail.isProposedPlanFeedItem
import si.goat.mobile.features.threads.detail.isSecretReplyValid
import si.goat.mobile.features.threads.detail.parseWorktreeSetupSnapshot
import si.goat.mobile.features.threads.detail.resolveAutomationScheduledTaskId
import si.goat.mobile.features.threads.detail.resolveWorktreeSetupSnapshot
import si.goat.mobile.features.threads.detail.saveProposedPlanToWorkspaceRpc
import si.goat.mobile.features.threads.detail.stripDisplayedPlanMarkdown
import si.goat.mobile.features.threads.detail.validateWorkspaceRelativePath
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.isNewTaskDeliveryDeferred
import si.goat.mobile.features.threads.newtask.newTaskSendGate
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class Beta17DetailP0WorktreeAutoTest {

    @Before
    fun resetMainDispatcher() = Dispatchers.resetMain()

    private class RecordingRpcClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        private val catalogOverride: MutableStateFlow<NewTaskCatalog>? = null,
        private val threadOverride: MutableStateFlow<ThreadDetailSnapshot?>? = null,
    ) : GoatCoreClient by base, LiveViewHostRpc {
        data class RpcCall(
            val environmentId: String?,
            val method: String,
            val params: JSONObject,
            val clientRequestId: String?,
        )

        val rpcCalls = mutableListOf<RpcCall>()
        val startNewTaskCalls = mutableListOf<NewTaskStartRequest>()
        val startFleetCalls = mutableListOf<NewTaskFleetStartRequest>()
        var rpcHandler: (RpcCall) -> CoreValueResult<String> = { CoreValueResult.Success("{}") }

        override val newTaskCatalog: StateFlow<NewTaskCatalog>
            get() = catalogOverride ?: base.newTaskCatalog

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
            threadOverride ?: base.observeThread(threadId)

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            val call = RpcCall(environmentId, method, JSONObject(params.toString()), clientRequestId)
            rpcCalls += call
            return rpcHandler(call)
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
            startNewTaskCalls += request
            return CoreValueResult.Success(NewTaskStarted(request.environmentId, "thr-local-1"))
        }

        override suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
            startFleetCalls += request
            return NewTaskFleetStartResult.Started("thr-fleet-1")
        }
    }

    private class ComposeHarness(private val root: RootForTest) {
        fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(350))

        private fun allNodes(): List<SemanticsNode> {
            fun collect(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::collect)
            return collect(root.semanticsOwner.rootSemanticsNode)
        }

        fun findByText(text: String): SemanticsNode? = allNodes().firstOrNull { n ->
            n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text } ||
                n.config.getOrNull(SemanticsProperties.EditableText)?.text == text
        }

        fun findByDescription(desc: String): SemanticsNode? = allNodes().firstOrNull { n ->
            desc in n.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }

        fun clickText(text: String) {
            val n = requireNotNull(findByText(text)) { "Node with text '$text' not found" }
            val clickable = findClickableAncestorOrSelf(n) ?: n
            clickable.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            idle()
        }

        fun clickDescription(desc: String) {
            val n = requireNotNull(findByDescription(desc)) { "Node with description '$desc' not found" }
            val clickable = findClickableAncestorOrSelf(n) ?: n
            clickable.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            idle()
        }

        fun setTextByDescription(desc: String, value: String) {
            val n = requireNotNull(findByDescription(desc)) { "Node with description '$desc' not found" }
            val editable = findSetTextNode(n) ?: n
            editable.config.getOrNull(SemanticsActions.SetText)?.action?.invoke(AnnotatedString(value))
            idle()
        }

        private fun findClickableAncestorOrSelf(node: SemanticsNode): SemanticsNode? {
            var cur: SemanticsNode? = node
            while (cur != null) {
                if (cur.config.getOrNull(SemanticsActions.OnClick) != null) return cur
                cur = cur.parent
            }
            return null
        }

        private fun findSetTextNode(node: SemanticsNode): SemanticsNode? {
            if (node.config.getOrNull(SemanticsActions.SetText) != null) return node
            return node.children.firstNotNullOfOrNull(::findSetTextNode)
        }
    }

    private fun mounted(content: @Composable () -> Unit, verify: ComposeHarness.() -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(150))
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            idle()
            val harness = ComposeHarness(requireNotNull(root) { "Compose RootForTest was not initialized" })
            harness.verify()
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    // -------------------------------------------------------------------------
    // 1. B18-DTL-01 (S2-13 P0): SecretRequestCard, HumanHandoffCard, UsageLimitRecoveryCard
    // -------------------------------------------------------------------------

    @Test
    fun b18_dtl_01_requestOpenedWireParsingAndControllerRpcs() = runTest(UnconfinedTestDispatcher()) {
        val secretJson = JSONObject()
            .put("type", "request.opened")
            .put("requestId", "req-sec-1")
            .put("kind", "secret")
            .put("summary", "API key required")
            .put(
                "secret",
                JSONObject()
                    .put("label", "OpenAI API Key")
                    .put("reason", "Needed for integration test")
                    .put("requestKind", "secret")
                    .put("placeholder", "sk-..."),
            )
        val parsedSecret = ThreadRequestWireParser.parseSecretRequest(secretJson, "env-1", "thr-1", "Mac Studio")
        assertNotNull(parsedSecret)
        assertEquals("req-sec-1", parsedSecret!!.requestId)
        assertEquals("OpenAI API Key", parsedSecret.label)
        assertEquals(InboxSecretKind.SECRET, parsedSecret.kind)
        assertEquals("sk-...", parsedSecret.placeholder)
        assertTrue(parsedSecret.privacyNote.contains("Never sent to the model"))

        // Validate fail-closed secret replies & encoding.
        assertFalse(isSecretReplyValid(InboxSecretKind.SECRET, InboxSecretReply.Save("   ")))
        assertTrue(isSecretReplyValid(InboxSecretKind.SECRET, InboxSecretReply.Save("tok-1")))
        assertEquals("save", encodeSecretAnswerJson(InboxSecretReply.Save("tok-1")).getString("type"))
        assertFalse(isSecretReplyValid(InboxSecretKind.LOGIN, InboxSecretReply.Login("user", "", "")))
        assertTrue(isSecretReplyValid(InboxSecretKind.LOGIN, InboxSecretReply.Login("user", "pass", "")))

        val handoffJson = JSONObject()
            .put("type", "request.opened")
            .put("requestId", "req-ho-1")
            .put("kind", "handoff")
            .put("summary", "Complete 2FA in browser")
            .put(
                "handoff",
                JSONObject()
                    .put("title", "Finish a step in GitHub")
                    .put("location", "The agent's browser tab (GitHub)")
                    .put("target", JSONObject().put("kind", "browser").put("tabId", "tab-1")),
            )
        val parsedHandoff = ThreadRequestWireParser.parseHandoffRequest(handoffJson, "env-1", "thr-1")
        assertNotNull(parsedHandoff)
        assertEquals("req-ho-1", parsedHandoff!!.requestId)
        assertEquals("Finish a step in GitHub", parsedHandoff.title)
        assertEquals("The agent's browser tab (GitHub)", parsedHandoff.location)

        val usageJson = JSONObject()
            .put("type", "request.opened")
            .put("requestId", "req-ul-1")
            .put("runId", "run-42")
            .put("kind", "usage_limit")
            .put("summary", "Rate limit reached for provider.")
            .put("resetAt", "2026-12-22T00:00:00Z")
        val parsedUsage = ThreadRequestWireParser.parseUsageLimitRecovery(usageJson, "env-1", "thr-1")
        assertNotNull(parsedUsage)
        assertEquals("req-ul-1", parsedUsage!!.requestId)
        assertEquals("run-42", parsedUsage.runId)
        assertEquals("2026-12-22T00:00:00Z", parsedUsage.resetAt)

        // Controller RPC wiring for Secret, Handoff, and Usage Limit.
        val secretFeedItem = LiveGoatCoreClientItemParser.parseFlatFeedItem(secretJson, 0, "now", "run-1", 1000L)!!
        val handoffFeedItem = LiveGoatCoreClientItemParser.parseFlatFeedItem(handoffJson, 1, "now", "run-1", 1001L)!!
        val usageFeedItem = LiveGoatCoreClientItemParser.parseFlatFeedItem(usageJson, 2, "now", "run-42", 1002L)!!
        val snap = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-1::thr-1",
                title = "Test",
                environmentName = "Mac Studio",
                modelLabel = "Gemini",
                isStreaming = false,
                items = listOf(usageFeedItem, handoffFeedItem, secretFeedItem),
            ),
        )
        val client = RecordingRpcClient(threadOverride = snap)
        val controller = ThreadFeedController("env-1::thr-1", client, backgroundScope)
        assertNotNull(controller.uiState.value.secretRequest)
        assertNotNull(controller.uiState.value.handoffRequest)
        assertNotNull(controller.uiState.value.usageLimitRecovery)

        controller.submitSecret("req-sec-1", InboxSecretReply.Save("secret-val"))
        controller.reviewHandoff("req-ho-1")
        controller.respondHandoff("req-ho-1", InboxHandoffAction.COMPLETED)
        controller.retryUsageLimit("run-42")
        controller.dismissUsageLimit("req-ul-1", "run-42")

        val methods = client.rpcCalls.map { it.method }
        assertTrue("answer_secret_request" in methods)
        assertTrue("handoff_take_over" in methods)
        assertTrue("resolve_request" in methods)
        assertTrue("retry_thread" in methods)
    }

    @Test
    fun b18_dtl_01_secretHandoffAndUsageLimitCardsRenderAndInteract() {
        var submittedKind: String? = null
        var submittedSecret: String? = null
        val secretReq = ThreadPendingSecretRequest(
            requestId = "req-sec-ui",
            threadId = "thr-1",
            environmentId = "env-1",
            label = "Deploy Token",
            reason = "Authenticate release upload",
            kind = InboxSecretKind.SECRET,
            placeholder = "Enter token",
            privacyNote = "Stored encrypted on Mac Studio. Never sent to the model or logs.",
        )
        mounted({
            ThreadSecretRequestCard(
                request = secretReq,
                canOperateThread = true,
                responding = false,
                onSubmit = { reply ->
                    submittedKind = reply.kind
                    submittedSecret = reply.fields["secret"]
                },
                onDecline = {},
            )
        }) {
            assertNotNull(findByText("Deploy Token"))
            val saveBefore = findByText("Save securely")!!
            assertTrue(SemanticsProperties.Disabled in saveBefore.config || SemanticsProperties.Disabled in (saveBefore.parent?.config ?: saveBefore.config))
            setTextByDescription("Deploy Token", "super-secret-token")
            clickText("Save securely")
            assertEquals("save", submittedKind)
            assertEquals("super-secret-token", submittedSecret)
        }

        val handoffActions = mutableListOf<String>()
        val handoffReq = ThreadPendingHandoffRequest(
            requestId = "req-ho-ui",
            threadId = "thr-1",
            environmentId = "env-1",
            title = "Finish sign-in",
            reason = "Browser needs MFA",
            location = "Agent browser tab",
            opened = false,
        )
        mounted({
            ThreadHumanHandoffCard(
                request = handoffReq,
                canOperateThread = true,
                isOffline = false,
                responding = false,
                onReview = { handoffActions += "opened" },
                onComplete = { handoffActions += "completed" },
                onDecline = { handoffActions += "declined" },
                onCancel = { handoffActions += "cancelled" },
            )
        }) {
            assertNotNull(findByText("Review request"))
            clickText("Review request")
            assertEquals(listOf("opened"), handoffActions)
        }

        val usageEvents = mutableListOf<String>()
        val recovery = ThreadUsageLimitRecoveryModel(
            requestId = "req-ul-ui",
            runId = "run-99",
            threadId = "thr-1",
            environmentId = "env-1",
            summary = "Codex usage limit hit",
            resetAt = null,
            resetUnknown = true,
        )
        mounted({
            ThreadUsageLimitRecoveryCard(
                recovery = recovery,
                canOperateThread = true,
                responding = false,
                onRetry = { usageEvents += "retry:${recovery.runId}" },
                onDismiss = { usageEvents += "dismiss:${recovery.requestId}" },
            )
        }) {
            assertNotNull(findByText("Usage limit reached"))
            clickText("Retry now")
            clickText("Not now")
            assertEquals(listOf("retry:run-99", "dismiss:req-ul-ui"), usageEvents)
        }
    }

    // -------------------------------------------------------------------------
    // 2. B18-DTL-02 (S2-14 P0): Actionable ProposedPlanCard
    // -------------------------------------------------------------------------

    @Test
    fun b18_dtl_02_proposedPlanCardActionsAndWorkspaceWriteFileRpc() = runTest(UnconfinedTestDispatcher()) {
        val markdown = "# Ship Beta 17\n\n## Summary\n\n1. Wire cards\n2. Run tests\n"
        assertEquals("Ship Beta 17", extractProposedPlanTitle(markdown))
        assertEquals("1. Wire cards\n2. Run tests", stripDisplayedPlanMarkdown(markdown))
        assertNull(validateWorkspaceRelativePath("../escape.md"))
        assertNull(validateWorkspaceRelativePath("/etc/passwd"))
        assertEquals("docs/plan.md", validateWorkspaceRelativePath("docs/plan.md"))

        val parsed = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = JSONObject()
                .put("id", "plan-1")
                .put("type", "proposed_plan")
                .put("markdown", markdown),
            seq = 12L,
            index = 0,
            timestampLabel = "now",
            runId = "run-1",
            tsMs = 1_700_000_000_000L,
            hostRequestIdByItemId = emptyMap(),
            runStartMsById = emptyMap(),
        )
        assertNotNull(parsed)
        assertTrue(isProposedPlanFeedItem(parsed!!))

        val client = RecordingRpcClient()
        val saveRes = saveProposedPlanToWorkspaceRpc(client, "env-1", "thr-1", "/repo/goat", "docs/plan.md", markdown)
        assertEquals(CoreActionResult.Accepted, saveRes)
        val writeCall = client.rpcCalls.first { it.method == "workspace_write_file" }
        assertEquals("docs/plan.md", writeCall.params.getString("relativePath"))
        assertEquals("/repo/goat", writeCall.params.getString("cwd"))
    }

    @Test
    fun b18_dtl_02_proposedPlanCardComposeActions() {
        val markdown = "# Ship Beta 17\n\n## Summary\n\n1. Wire cards\n2. Run tests\n"
        val invoked = mutableListOf<String>()
        mounted({
            ThreadProposedPlanCard(
                markdown = markdown,
                canOperateThread = true,
                workspaceRoot = "/repo/goat",
                isStreaming = false,
                onApprove = { invoked += "approve" },
                onRevise = { feedback -> invoked += "revise:$feedback" },
                onSaveToWorkspace = { path ->
                    invoked += "save:$path"
                    CoreActionResult.Accepted
                },
                onCopy = { invoked += "copy" },
            )
        }) {
            assertNotNull(findByText("Ship Beta 17"))
            clickText("Approve & Proceed")
            clickText("Revise / Reject")
            assertNotNull(findByText("Save to workspace"))
            assertTrue("approve" in invoked)
        }
    }

    // -------------------------------------------------------------------------
    // 3. B18-DTL-03 (S2-09 P0 — PR #6872): delete_attachment_upload & fleet immediate send
    // -------------------------------------------------------------------------

    @Test
    fun b18_dtl_03_removeAttachmentCallsDeleteAttachmentUploadAndFleetNeverDefers() = runTest(UnconfinedTestDispatcher()) {
        assertFalse(isNewTaskDeliveryDeferred(isFleetTarget = true, connected = false))
        assertFalse(isNewTaskDeliveryDeferred(isFleetTarget = true, connected = true))
        assertTrue(isNewTaskDeliveryDeferred(isFleetTarget = false, connected = false))
        assertFalse(isNewTaskDeliveryDeferred(isFleetTarget = false, connected = true))

        val fleetEnv = NewTaskEnvironment(
            environmentId = "peer-mac",
            label = "Mac Studio",
            phase = NewTaskConnectionPhase.OFFLINE,
            statusText = "Offline",
            canOperate = true,
            fleet = NewTaskFleetMachine(
                transportEnvironmentId = "hub-1",
                status = NewTaskFleetStatus.ONLINE,
            ),
        )
        val hubEnv = NewTaskEnvironment(
            environmentId = "hub-1",
            label = "Hub",
            phase = NewTaskConnectionPhase.OFFLINE,
            statusText = "Offline",
            canOperate = true,
        )
        val project = NewTaskProject(
            id = "proj-1",
            environmentId = "peer-mac",
            title = "goat",
            workspaceRoot = "/work/goat",
            isGitRepo = true,
        )
        val catalog = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                hasLoadedProjects = true,
                environments = listOf(hubEnv, fleetEnv),
                projects = listOf(project),
            ),
        )
        val client = RecordingRpcClient(catalogOverride = catalog)
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(client, store, backgroundScope)
        val model = ComposerModelOption("m-1", "Gemini", "antigravity", listOf("High"), listOf("Code"))
        store.update("req-1") {
            it.copy(
                project = project.ref,
                text = "Run checks",
                modelsFor = project.ref,
                models = NewTaskLoad.Loaded(listOf(model)),
                selection = ComposerSelection(modelId = "m-1", modelLabel = "Gemini", effort = "High", mode = "Code"),
                attachments = listOf(
                    ComposerAttachment("srv-att-123", "spec.pdf", AttachmentKind.FILE, "12 KB", uriString = null),
                    ComposerAttachment("srv-att-discard", "notes.txt", AttachmentKind.FILE, "4 KB", uriString = null),
                ),
            )
        }

        // Offline fleet draft gate must NOT allow queuing offline.
        val gate = newTaskSendGate(store.get("req-1"), project, catalog.value)
        assertFalse(gate.allowed)
        assertNotNull(gate.reason)

        // Remove server-uploaded attachment -> fires delete_attachment_upload on relaying hub.
        controller.removeAttachment("req-1", "srv-att-123")
        assertTrue(
            client.rpcCalls.any {
                it.method == "delete_attachment_upload" &&
                    it.params.optString("attachmentId") == "srv-att-123" &&
                    it.environmentId == "hub-1"
            },
        )

        // Offline fleet draft MUST refuse explicitly and NEVER enqueue into local outbox (`startNewTask`).
        val outcome = controller.start("req-1", project)
        assertTrue(outcome is NewTaskStartOutcome.Refused)
        assertTrue(client.startNewTaskCalls.isEmpty())

        // Discarding draft cleans up remaining server-uploaded attachments via delete_attachment_upload.
        controller.discardDraft("req-1")
        assertTrue(
            client.rpcCalls.any {
                it.method == "delete_attachment_upload" &&
                    it.params.optString("attachmentId") == "srv-att-discard" &&
                    it.environmentId == "hub-1"
            },
        )

        // ThreadViewModel attachment removal also dispatches delete_attachment_upload for server uploads.
        val vm = ThreadViewModel("hub-1::thr-1", client, backgroundScope)
        vm.addAttachments(listOf(ComposerAttachment("srv-att-999", "log.txt", AttachmentKind.FILE, "2 KB", uriString = null)))
        vm.removeAttachment("srv-att-999")
        assertTrue(
            client.rpcCalls.any {
                it.method == "delete_attachment_upload" &&
                    it.params.optString("attachmentId") == "srv-att-999"
            },
        )
    }

    // -------------------------------------------------------------------------
    // 4. B18-DTL-04 (S2-10 P1): Queue strip edit/reorder/promote/stopHeldTurn & revert_checkpoint
    // -------------------------------------------------------------------------

    @Test
    fun b18_dtl_04_queueStripAndRevertCheckpointWireCanonicalRpcs() = runTest(UnconfinedTestDispatcher()) {
        val client = RecordingRpcClient()
        val feedback = mutableListOf<String>()
        val coordinator = ThreadControlCoordinator(
            threadKey = "env-1::thr-7",
            environmentId = "env-1",
            coreClient = client,
            scope = backgroundScope,
            onFeedback = { feedback += it },
        )

        coordinator.editQueuedInput("inp-1", "Updated prompt")
        coordinator.moveQueuedInputDown(listOf("inp-1", "inp-2"), "inp-1")
        coordinator.promoteQueuedToSteer("inp-2")
        coordinator.stopHeldTurn("native-turn-5")
        coordinator.revertCheckpoint(restoreFiles = true, turn = 2, undo = false)

        val methods = client.rpcCalls.map { it.method }
        assertTrue("edit_queued" in methods)
        assertTrue("reorder_queued" in methods)
        assertTrue("promote_to_steer" in methods)
        assertTrue("stop_held_turn" in methods)
        assertTrue("revert_checkpoint" in methods)
        val reorderCall = client.rpcCalls.first { it.method == "reorder_queued" }
        assertEquals(JSONArray(listOf("inp-2", "inp-1")).toString(), reorderCall.params.getJSONArray("inputIds").toString())
        val revertCall = client.rpcCalls.first { it.method == "revert_checkpoint" }
        assertEquals(2, revertCall.params.getInt("turn"))
        assertTrue(revertCall.params.getBoolean("restoreFiles"))
    }

    @Test
    fun b18_dtl_04_queueStripComposeInteraction() {
        val stripActions = mutableListOf<String>()
        val queuedItems = listOf(
            OutboxMessageItem("inp-1", "thr-7", "First queued", status = OutboxStatus.QUEUED),
            OutboxMessageItem("inp-2", "thr-7", "Second queued", status = OutboxStatus.QUEUED),
        )
        mounted({
            ThreadQueueStrip(
                queuedItems = queuedItems,
                heldTurnId = "native-turn-5",
                initialExpanded = true,
                onEdit = { id, text -> stripActions += "edit:$id:$text" },
                onMoveUp = { id -> stripActions += "up:$id" },
                onMoveDown = { id -> stripActions += "down:$id" },
                onPromoteToSteer = { id -> stripActions += "steer:$id" },
                onCancel = { id -> stripActions += "cancel:$id" },
                onResumeQueue = { stripActions += "resume" },
                onStopHeldTurn = { id -> stripActions += "stopHeld:$id" },
            )
        }) {
            assertNotNull(findByText("2 queued"))
            clickText("Stop held turn")
            assertTrue("stopHeld:native-turn-5" in stripActions)
        }
    }

    // -------------------------------------------------------------------------
    // 5. B18-THR-01 (P0): Worktree Setup card/sheet + cancel_worktree_setup
    // -------------------------------------------------------------------------

    @Test
    fun b18_thr_01_worktreeSetupCardSequenceAndCancelRpc() = runTest(UnconfinedTestDispatcher()) {
        val older = WorktreeSetupSnapshot(
            threadId = "thr-wt",
            phase = WorktreeSetupPhase.RUNNING,
            startedAtMs = 1_000L,
            endedAtMs = null,
            branch = "feat/x",
            baseRef = "goat2",
            worktreePath = "/wt/x",
            setupScript = null,
            stages = listOf(
                WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.RUNNING, percent = 45),
            ),
            error = null,
            sequence = 2,
        )
        val stale = older.copy(sequence = 1)
        assertEquals(older, resolveWorktreeSetupSnapshot("thr-wt", stale, older))

        val parsed = parseWorktreeSetupSnapshot(
            JSONObject()
                .put("threadId", "thr-wt")
                .put("phase", "running")
                .put("sequence", 3)
                .put(
                    "stages",
                    JSONArray().put(JSONObject().put("id", "checkout").put("status", "running").put("percent", 70)),
                ),
        )
        assertNotNull(parsed)
        assertEquals(3, parsed!!.sequence)

        val client = RecordingRpcClient()
        val cancelResult = cancelWorktreeSetupRpc(client, "env-1", "thr-wt")
        assertEquals(CoreActionResult.Accepted, cancelResult)
        assertTrue(
            client.rpcCalls.any {
                it.method == "cancel_worktree_setup" && it.params.optString("threadId") == "thr-wt"
            },
        )
    }

    @Test
    fun b18_thr_01_worktreeSetupCardComposeRender() {
        val snapshot = WorktreeSetupSnapshot(
            threadId = "thr-wt",
            phase = WorktreeSetupPhase.FAILED,
            startedAtMs = 1_000L,
            endedAtMs = 4_000L,
            branch = "feat/x",
            baseRef = "goat2",
            worktreePath = "/wt/x",
            setupScript = null,
            stages = listOf(
                WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.FAILED, detail = "dirty"),
            ),
            error = "checkout failed",
            sequence = 2,
        )
        var openedDetails = false
        mounted({
            WorktreeSetupCard(
                snapshot = snapshot,
                turnStarted = false,
                detailsOpen = false,
                foldAvailable = false,
                onOpenDetails = { openedDetails = true },
                onCancel = {},
                onWorkLocally = null,
            )
        }) {
            assertNotNull(findByText("Worktree setup failed"))
            clickText("Details")
            assertTrue(openedDetails)
        }
    }

    // -------------------------------------------------------------------------
    // 6. JUN Screenshot Fix: ThreadAutomationMessageRow + ItemParser attribution
    // -------------------------------------------------------------------------

    @Test
    fun jun_automationPromptParsedAndRenderedAsCollapsibleRightAlignedBubble() {
        val automationItemJson = JSONObject()
            .put("id", "msg-auto-1")
            .put("messageId", "msg-auto-1")
            .put("type", "user_message")
            .put("createdBy", "automation")
            .put("scheduledTaskId", "sched-daily-1")
            .put("text", "Run nightly diagnostics\nCheck all CI buckets and summarize.")

        val parsed = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = automationItemJson,
            seq = 50L,
            index = 0,
            timestampLabel = "09:00",
            runId = "run-auto-1",
            tsMs = 1_700_000_000_000L,
            hostRequestIdByItemId = emptyMap(),
            runStartMsById = emptyMap(),
        )
        assertNotNull(parsed)
        assertEquals(ThreadMessageKind.USER, parsed!!.kind)
        assertTrue(isAutomationFeedItem(parsed))
        assertEquals("sched-daily-1", resolveAutomationScheduledTaskId(parsed))

        // Agent-attributed non-automation message stays internal delivery (never bare unwrapped text).
        val agentItemJson = JSONObject()
            .put("id", "msg-agent-1")
            .put("messageId", "msg-agent-1")
            .put("type", "user_message")
            .put("createdBy", "agent")
            .put("inputAttribution", "agent")
            .put("text", "Please verify this build.")
        val parsedAgent = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = agentItemJson,
            seq = 51L,
            index = 1,
            timestampLabel = "09:01",
            runId = "run-agent-1",
            tsMs = 1_700_000_001_000L,
            hostRequestIdByItemId = emptyMap(),
            runStartMsById = emptyMap(),
        )
        assertNotNull(parsedAgent)
        assertEquals(ThreadMessageKind.SYSTEM, parsedAgent!!.kind)
        assertTrue(parsedAgent.isInternalDelivery)
        assertFalse(isAutomationFeedItem(parsedAgent))

        var openedAutomation: String? = null
        var copiedText: String? = null
        mounted({
            ThreadAutomationMessageRow(
                item = parsed,
                scheduledTaskId = resolveAutomationScheduledTaskId(parsed),
                taskTitle = null,
                onCopy = { copiedText = it },
                onOpenAutomation = { openedAutomation = it },
                onOpenThreadLink = null,
            )
        }) {
            // Collapsed by default: shows "Automation" + 1-line summary, hides "Open automation".
            assertNotNull(findByText("Automation"))
            assertNotNull(findByText("Run nightly diagnostics"))
            assertNull(findByText("Open automation"))

            // Tap expands full prompt + "Open automation" + timestamp + copy.
            clickText("Automation")
            assertNotNull(findByText("Open automation"))
            clickText("Open automation")
            assertEquals("sched-daily-1", openedAutomation)
            clickDescription("Copy prompt")
            assertEquals(parsed.body, copiedText)
        }
    }
}
