package si.goat.mobile

import android.content.Context
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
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
import java.util.Locale
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.work.BotWorkStallAndApiCodec
import si.goat.mobile.features.bots.work.BotWorkStallAndApiController
import si.goat.mobile.features.bots.work.BotWorkStallAndApiUi
import si.goat.mobile.features.bots.work.StalledBotWorkItem
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.archive.DeletedThreadRecoveryCodec
import si.goat.mobile.features.settings.archive.DeletedThreadRecoveryController
import si.goat.mobile.features.settings.archive.DeletedThreadRecoverySection
import si.goat.mobile.features.settings.archive.SettingsArchiveScreen
import si.goat.mobile.features.settings.storage.ActiveProjectCloneItem
import si.goat.mobile.features.settings.storage.HostStorageCleanupCodec
import si.goat.mobile.features.settings.storage.HostStorageCleanupController
import si.goat.mobile.features.settings.storage.HostStorageCleanupUi
import si.goat.mobile.features.settings.storage.WorktreeRemovalCandidate
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.CheckpointRestoreResult
import si.goat.mobile.features.threads.CodexHooksRequestSpec
import si.goat.mobile.features.threads.ExtendedThreadOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadLocationResult
import si.goat.mobile.features.threads.WorktreeRemoveTarget
import si.goat.mobile.features.threads.detail.ThreadExtendedControlsCodec
import si.goat.mobile.features.threads.detail.ThreadExtendedControlsController
import si.goat.mobile.features.threads.detail.ThreadExtendedControlsUi
import si.goat.mobile.features.threads.list.ChannelAttentionKind
import si.goat.mobile.features.threads.list.LiveAttentionStrip
import si.goat.mobile.features.threads.list.ThreadGroupCardInfo
import si.goat.mobile.features.threads.list.ThreadGroupMemberInputSpec
import si.goat.mobile.features.threads.list.ThreadGroupRole
import si.goat.mobile.features.threads.list.ThreadGroupsAndAttentionController
import si.goat.mobile.features.threads.list.ThreadGroupsSection
import si.goat.mobile.features.threads.list.ThreadGroupsWireCodec

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20DeadRpcsRecoveryGroupsTest {

    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
    }

    private class RecordingLiveViewRpc(
        override val liveViewDispatcher: CoroutineDispatcher,
        private val rpcHandler: (envId: String?, method: String, params: JSONObject, crq: String?) -> CoreValueResult<String>,
    ) : LiveViewHostRpc {
        data class RpcCall(val envId: String?, val method: String, val params: JSONObject, val crq: String?)
        data class SubCall(val scopeId: String, val envId: String?, val topic: String, val params: JSONObject?, val subId: String)

        val rpcCalls = mutableListOf<RpcCall>()
        val subscriptions = mutableListOf<SubCall>()
        val unsubscriptions = mutableListOf<Pair<String?, String>>()
        private var nextSub = 1

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            rpcCalls += RpcCall(environmentId, method, JSONObject(params.toString()), clientRequestId)
            return rpcHandler(environmentId, method, params, clientRequestId)
        }

        override fun subscribeLiveViewTopicWithId(
            scopeId: String,
            environmentId: String?,
            topic: String,
            params: JSONObject?,
        ): String {
            val id = "sub_${nextSub++}"
            subscriptions += SubCall(scopeId, environmentId, topic, params?.let { JSONObject(it.toString()) }, id)
            return id
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
            unsubscriptions += environmentId to subId
        }
    }

    private class FakeExtendedOpsClient : ExtendedThreadOperationsClient {
        val calls = mutableListOf<String>()
        var restoreResult: CoreValueResult<CheckpointRestoreResult> = CoreValueResult.Success(
            CheckpointRestoreResult(
                status = "planned",
                planHash = "a".repeat(64),
                redoId = null,
                created = 1,
                modified = 2,
                deleted = 0,
                raw = JSONObject().put("status", "planned"),
            ),
        )
        var redoResult: CoreValueResult<CheckpointRestoreResult> = CoreValueResult.Success(
            CheckpointRestoreResult(
                status = "restored",
                planHash = null,
                redoId = "b".repeat(64),
                created = 0,
                modified = 1,
                deleted = 0,
                raw = JSONObject().put("status", "restored"),
            ),
        )
        var hooksResult: CoreValueResult<JSONObject> = CoreValueResult.Success(
            JSONObject().put(
                "codexHooks",
                JSONObject()
                    .put("status", "ok")
                    .put("bypassHookTrust", false)
                    .put(
                        "entries",
                        JSONArray().put(
                            JSONObject()
                                .put("cwd", "/Users/jun/Developer/goat")
                                .put(
                                    "hooks",
                                    JSONArray()
                                        .put(
                                            JSONObject()
                                                .put("hookId", "codex_hook_lint")
                                                .put("eventName", "preToolUse")
                                                .put("matcher", "Bash")
                                                .put("sourcePath", ".codex/hooks.json")
                                                .put("enabled", true)
                                                .put("isManaged", false)
                                                .put("currentHash", "sha256_abc")
                                                .put("trustStatus", "trusted"),
                                        )
                                        .put(
                                            JSONObject()
                                                .put("hookId", "codex_hook_managed")
                                                .put("eventName", "stop")
                                                .put("sourcePath", "/etc/codex/hooks.json")
                                                .put("enabled", true)
                                                .put("isManaged", true)
                                                .put("currentHash", "sha256_mng")
                                                .put("trustStatus", "trusted"),
                                        ),
                                ),
                        ),
                    ),
            ),
        )
        var locateResult: CoreValueResult<ThreadLocationResult> = CoreValueResult.Success(
            ThreadLocationResult("thr_42", "node_mac_studio", "Mac Studio", JSONObject()),
        )

        override suspend fun checkpointRestore(
            threadId: String,
            checkpointId: String,
            dryRun: Boolean,
            expectedPlanHash: String?,
        ): CoreValueResult<CheckpointRestoreResult> {
            calls += "checkpoint_restore:$threadId:$checkpointId:$dryRun:$expectedPlanHash"
            return if (dryRun) {
                restoreResult
            } else {
                CoreValueResult.Success(
                    CheckpointRestoreResult("restored", expectedPlanHash, "c".repeat(64), 1, 2, 0, JSONObject()),
                )
            }
        }

        override suspend fun checkpointRedo(threadId: String, redoId: String): CoreValueResult<CheckpointRestoreResult> {
            calls += "checkpoint_redo:$threadId:$redoId"
            return redoResult
        }

        override suspend fun codexHooks(environmentId: String?, request: CodexHooksRequestSpec): CoreValueResult<JSONObject> {
            calls += "codex_hooks:${request::class.simpleName}"
            return hooksResult
        }

        override suspend fun cancelProjectClone(environmentId: String?, cloneId: String): CoreActionResult {
            calls += "cancel_project_clone:$cloneId"
            return CoreActionResult.Accepted
        }

        override suspend fun removeWorktree(
            environmentId: String?,
            target: WorktreeRemoveTarget,
            force: Boolean?,
            deleteBranch: Boolean?,
            deleteUnsavedBranch: Boolean?,
        ): CoreValueResult<JSONObject> {
            calls += "remove_worktree:$target:$force:$deleteBranch"
            return CoreValueResult.Success(JSONObject().put("removed", true))
        }

        override suspend fun openMachine(environmentId: String?, machineNodeId: String, machineName: String): CoreActionResult {
            calls += "open_machine:$machineNodeId:$machineName"
            return CoreActionResult.Accepted
        }

        override suspend fun locateThread(environmentId: String?, threadId: String): CoreValueResult<ThreadLocationResult> {
            calls += "locate_thread:$threadId"
            return locateResult
        }

        override suspend fun runStorageCleanup(environmentId: String?, background: Boolean): CoreValueResult<JSONObject> {
            calls += "run_storage_cleanup:$background"
            return CoreValueResult.Success(
                JSONObject().put("runId", "cln_run_1").put("state", "running"),
            )
        }
    }

    private class FakeThreadExtendedActions : ThreadExtendedActionsClient {
        val calls = mutableListOf<String>()

        override suspend fun rewindThreadBranch(threadId: String, targetRunId: String, newText: String?): CoreActionResult {
            calls += "rewind_branch:$threadId:$targetRunId:$newText"
            return CoreActionResult.Accepted
        }

        override suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> {
            calls += "pre_compact_fork:$threadId"
            return CoreActionResult.Accepted to "env_1::thr_forked_99"
        }

        override suspend fun sendChatApproval(threadId: String, text: String, binding: ChatApprovalBinding): CoreActionResult {
            calls += "send_chat_approval:$threadId:$text:${binding.requestId}"
            return CoreActionResult.Accepted
        }

        override suspend fun stopStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult {
            calls += "work_stall_stop:$workerThreadId:$runId:$lastActivityAt"
            return CoreActionResult.Accepted
        }

        override suspend fun waitOnStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult {
            calls += "work_stall_wait:$workerThreadId:$runId:$lastActivityAt"
            return CoreActionResult.Accepted
        }
    }

    private fun composeAndCollectTexts(content: @androidx.compose.runtime.Composable () -> Unit): List<String> {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent { GoatNativeTheme { content() } }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200))
        val rootView = activity.window.decorView
        val texts = mutableListOf<String>()
        fun walkViews(v: android.view.View) {
            if (v is ViewRootForTest) {
                v.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false).forEach { node ->
                    collectNodeTexts(node, texts)
                }
            }
            if (v is android.view.ViewGroup) {
                for (i in 0 until v.childCount) walkViews(v.getChildAt(i))
            }
        }
        walkViews(rootView)
        controller.pause().stop().destroy()
        return texts
    }

    private fun collectNodeTexts(node: SemanticsNode, out: MutableList<String>) {
        node.config.getOrNull(SemanticsProperties.Text)?.forEach { out += it.text }
        node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { out += it }
    }

    // ---- U-P0-12: 7-Day Deleted Thread Recovery ----

    @Test
    fun deleteReceiptCodecValidatesAndParsesActiveReceipts() {
        assertNull(DeletedThreadRecoveryCodec.receiptActionParams(""))
        assertNull(DeletedThreadRecoveryCodec.receiptActionParams("   "))
        assertNull(DeletedThreadRecoveryCodec.receiptActionParams("bad id with spaces"))
        assertNull(DeletedThreadRecoveryCodec.receiptActionParams("bad\nid"))
        val valid = DeletedThreadRecoveryCodec.receiptActionParams("rcpt_01")
        assertNotNull(valid)
        assertEquals("rcpt_01", valid!!.getString("receiptId"))

        val payload = JSONObject().put(
            "deleteReceipts",
            JSONArray()
                .put(
                    JSONObject()
                        .put("receiptId", "rcpt_active")
                        .put("threadId", "thr_1")
                        .put("title", "Fix Android build")
                        .put("projectId", "proj_goat")
                        .put("branch", "feat/recovery")
                        .put("deletedAt", "2026-12-20T01:00:00Z")
                        .put("expiresAt", "2026-12-27T01:00:00Z"),
                )
                .put(
                    JSONObject()
                        .put("receiptId", "rcpt_already_restored")
                        .put("threadId", "thr_2")
                        .put("title", "Restored")
                        .put("deletedAt", "2026-12-20T01:00:00Z")
                        .put("expiresAt", "2026-12-27T01:00:00Z")
                        .put("restoredAt", "2026-12-21T00:00:00Z"),
                ),
        )
        val parsed = DeletedThreadRecoveryCodec.parseDeleteReceipts(payload)
        assertEquals(1, parsed.size)
        assertEquals("rcpt_active", parsed.first().receiptId)
        assertEquals("Fix Android build", parsed.first().title)
        assertEquals("feat/recovery", parsed.first().branch)
    }

    @Test
    fun deletedThreadRecoveryControllerLoadsRestoresAndPurgesReceipts() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val rpc = RecordingLiveViewRpc(dispatcher) { _, method, params, _ ->
            when (method) {
                "list_delete_receipts" -> CoreValueResult.Success(
                    JSONObject().put(
                        "deleteReceipts",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("receiptId", "rcpt_1")
                                    .put("threadId", "thr_1")
                                    .put("title", "Deleted thread one")
                                    .put("deletedAt", "2026-12-20T00:00:00Z")
                                    .put("expiresAt", "2026-12-27T00:00:00Z"),
                            )
                            .put(
                                JSONObject()
                                    .put("receiptId", "rcpt_2")
                                    .put("threadId", "thr_2")
                                    .put("title", "Deleted thread two")
                                    .put("deletedAt", "2026-12-21T00:00:00Z")
                                    .put("expiresAt", "2026-12-28T00:00:00Z"),
                            ),
                    ).toString(),
                )
                "restore_deleted_thread" -> CoreValueResult.Success(
                    JSONObject().put("threadId", "thr_1").toString(),
                )
                "purge_delete_receipt" -> CoreValueResult.Success(
                    JSONObject().put("purgedDeleteReceiptId", params.optString("receiptId")).toString(),
                )
                else -> CoreValueResult.Failure("unexpected $method")
            }
        }
        var restoredCount = 0
        var purgedCount = 0
        val controller = DeletedThreadRecoveryController(
            rpc = rpc,
            environmentId = "env_local",
            scope = this,
            onRestored = { _, _ -> restoredCount++ },
            onPurged = { _ -> purgedCount++ },
        )

        controller.load()
        advanceUntilIdle()
        assertEquals(2, controller.state.value.receipts.size)
        assertFalse(controller.state.value.isLoading)

        controller.restore("rcpt_1")
        advanceUntilIdle()
        assertEquals(1, controller.state.value.receipts.size)
        assertEquals("rcpt_2", controller.state.value.receipts.first().receiptId)
        assertEquals(1, restoredCount)

        controller.purge("rcpt_2")
        advanceUntilIdle()
        assertTrue(controller.state.value.receipts.isEmpty())
        assertEquals(1, purgedCount)

        assertEquals(
            listOf("list_delete_receipts", "restore_deleted_thread", "purge_delete_receipt"),
            rpc.rpcCalls.map { it.method },
        )
    }

    @Test
    fun archiveScreenRendersRecentlyDeletedSectionInEnglishAndKorean() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val rpc = RecordingLiveViewRpc(dispatcher) { _, method, _, _ ->
            if (method == "list_delete_receipts") {
                CoreValueResult.Success(
                    JSONObject().put(
                        "deleteReceipts",
                        JSONArray().put(
                            JSONObject()
                                .put("receiptId", "rcpt_ui")
                                .put("threadId", "thr_ui")
                                .put("title", "Recoverable thread")
                                .put("deletedAt", "2026-12-20T00:00:00Z")
                                .put("expiresAt", "2026-12-27T00:00:00Z"),
                        ),
                    ).toString(),
                )
            } else {
                CoreValueResult.Success("{}")
            }
        }
        val controller = DeletedThreadRecoveryController(rpc, "env_1", this)
        controller.load()
        advanceUntilIdle()

        val enTexts = composeAndCollectTexts {
            DeletedThreadRecoverySection(state = controller.state.value, onRetry = {}, onRestore = {}, onPurge = {})
        }
        assertTrue("Expected EN heading in $enTexts", enTexts.any { it.contains("Recently deleted", ignoreCase = true) })
        assertTrue("Expected receipt title in $enTexts", enTexts.any { it.contains("Recoverable thread") })

        Locale.setDefault(Locale.KOREA)
        val koTexts = composeAndCollectTexts {
            DeletedThreadRecoverySection(state = controller.state.value, onRetry = {}, onRestore = {}, onPurge = {})
        }
        assertTrue("Expected KO heading in $koTexts", koTexts.any { it.contains("최근 삭제") })
    }

    // ---- U-P0-13: Phase 3A Manual Thread Grouping & Live Attention ----

    @Test
    fun threadGroupsAndAttentionCodecMatchesRustContracts() {
        val create = ThreadGroupsWireCodec.createGroupParams(
            title = "Release Train",
            projectId = "proj_1",
            members = listOf(ThreadGroupMemberInputSpec(threadId = "thr_a", role = ThreadGroupRole.MEMBER)),
            rollbackOnEmpty = false,
        )
        assertNotNull(create)
        val req = create!!.getJSONObject("request")
        assertEquals("create_group", req.getString("op"))
        assertEquals("Release Train", req.getJSONObject("input").getString("title"))
        assertFalse(req.getJSONObject("input").getBoolean("rollbackOnEmpty"))

        // Title > 120 Unicode code points must fail closed; 120 surrogate-pair emoji code points (240 UTF-16 chars) must pass.
        assertNull(ThreadGroupsWireCodec.createGroupParams(title = "x".repeat(121)))
        assertNotNull(ThreadGroupsWireCodec.createGroupParams(title = "\uD83D\uDE80".repeat(120)))
        assertNull(ThreadGroupsWireCodec.createGroupParams(title = "\uD83D\uDE80".repeat(121)))
        // Reason > 500 Unicode code points must fail closed.
        assertNull(ThreadGroupsWireCodec.forceStopParams(threadId = "thr_1", reason = "r".repeat(501)))
        // machineId / host regex must match Rust is_valid_thread_group_machine_id.
        assertNull(ThreadGroupsWireCodec.forceStopParams(threadId = "thr_1", host = "-bad"))
        assertNull(ThreadGroupsWireCodec.forceStopParams(threadId = "thr_1", host = "bad/host"))
        assertNotNull(ThreadGroupsWireCodec.forceStopParams(threadId = "thr_1", host = "node_1.local-a"))
        assertNull(
            ThreadGroupsWireCodec.createGroupParams(
                title = "Bad member",
                members = listOf(ThreadGroupMemberInputSpec(threadId = "thr_1", machineId = "-invalid")),
            ),
        )

        val groupFrame = JSONObject()
            .put("type", "thread_groups")
            .put("subId", "sub_1")
            .put(
                "groups",
                JSONArray().put(
                    JSONObject()
                        .put("groupId", "tg_1")
                        .put("title", "Beta .20")
                        .put("ownerMachine", "node_a")
                        .put("projectId", "proj_1")
                        .put("createdBy", "person")
                        .put("rollbackOnEmpty", false)
                        .put("position", 0)
                        .put("revision", 3)
                        .put("createdAt", "2026-12-22T00:00:00Z")
                        .put("updatedAt", "2026-12-22T00:05:00Z")
                        .put(
                            "members",
                            JSONArray().put(
                                JSONObject()
                                    .put("machineId", "node_b")
                                    .put("threadId", "thr_worker")
                                    .put("role", "child"),
                            ),
                        ),
                ),
            )
        val parsedGroups = ThreadGroupsWireCodec.parseThreadGroupsFrame(groupFrame)
        assertNotNull(parsedGroups)
        assertEquals(1, parsedGroups!!.groups.size)
        assertEquals("tg_1", parsedGroups.groups.first().groupId)
        assertEquals(ThreadGroupRole.CHILD, parsedGroups.groups.first().members.first().role)

        val attentionFrame = JSONObject()
            .put("type", "attention")
            .put("subId", "sub_2")
            .put("gap", JSONObject().put("from", 5).put("to", 10))
            .put(
                "events",
                JSONArray().put(
                    JSONObject()
                        .put("botId", "bot_1")
                        .put("threadId", "thr_bot")
                        .put("eventId", "evt_11")
                        .put("sequence", 11)
                        .put("kind", "approval")
                        .put("generation", 2)
                        .put("occurredAt", "2026-12-22T00:10:00Z")
                        .put("botName", "Deploy Bot"),
                ),
            )
        val parsedAttention = ThreadGroupsWireCodec.parseAttentionFrame(attentionFrame)
        assertNotNull(parsedAttention)
        assertEquals(5L, parsedAttention!!.gap?.from)
        assertEquals(10L, parsedAttention.gap?.to)
        assertEquals(ChannelAttentionKind.APPROVAL, parsedAttention.events.first().kind)
        assertEquals("Deploy Bot", parsedAttention.events.first().botName)

        // Invalid AttentionGap (from > to, missing to, or non-object) must fail closed.
        val badGap = JSONObject()
            .put("type", "attention")
            .put("subId", "sub_2")
            .put("gap", JSONObject().put("from", 12).put("to", 10))
            .put("events", JSONArray())
        assertNull(ThreadGroupsWireCodec.parseAttentionFrame(badGap))
        val missingToGap = JSONObject()
            .put("type", "attention")
            .put("subId", "sub_2")
            .put("gap", JSONObject().put("from", 1))
            .put("events", JSONArray())
        assertNull(ThreadGroupsWireCodec.parseAttentionFrame(missingToGap))
    }

    @Test
    fun threadGroupsAndAttentionControllerSubscribesMutatesAndForceStops() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val rpc = RecordingLiveViewRpc(dispatcher) { _, method, params, _ ->
            if (method == "orchestration_change") {
                val op = params.getJSONObject("request").getString("op")
                when (op) {
                    "create_group" -> CoreValueResult.Success(
                        JSONObject().put(
                            "threadGroup",
                            JSONObject()
                                .put("groupId", "tg_new")
                                .put("title", "Backend")
                                .put("ownerMachine", "node_local")
                                .put("createdBy", "person")
                                .put("rollbackOnEmpty", false)
                                .put("position", 0)
                                .put("revision", 1)
                                .put("createdAt", "2026-12-22T00:00:00Z")
                                .put("updatedAt", "2026-12-22T00:00:00Z")
                                .put("members", JSONArray()),
                        ).toString(),
                    )
                    "update_group" -> CoreValueResult.Success(
                        JSONObject().put(
                            "threadGroup",
                            JSONObject()
                                .put("groupId", "tg_new")
                                .put("title", "Backend v2")
                                .put("ownerMachine", "node_local")
                                .put("createdBy", "person")
                                .put("rollbackOnEmpty", false)
                                .put("position", 0)
                                .put("revision", 2)
                                .put("createdAt", "2026-12-22T00:00:00Z")
                                .put("updatedAt", "2026-12-22T00:01:00Z")
                                .put("members", JSONArray()),
                        ).toString(),
                    )
                    "force_stop" -> CoreValueResult.Success(
                        JSONObject().put(
                            "forceStop",
                            JSONObject().put("auditId", "aud_1").put("status", "stopped"),
                        ).toString(),
                    )
                    "delete_group" -> CoreValueResult.Success(
                        JSONObject().put(
                            "threadGroupDeleted",
                            JSONObject().put("groupId", "tg_new").put("deleted", true),
                        ).toString(),
                    )
                    else -> CoreValueResult.Failure("unknown op $op")
                }
            } else {
                CoreValueResult.Failure("unexpected $method")
            }
        }

        val controller = ThreadGroupsAndAttentionController(rpc, "env_local", this)
        controller.start()
        assertEquals(listOf("subscribe_thread_groups", "subscribe_attention"), rpc.subscriptions.map { it.topic })

        controller.createGroup(title = "Backend", projectId = "proj_1")
        advanceUntilIdle()
        assertEquals(1, controller.groupsState.value.groups.size)
        assertEquals("Backend", controller.groupsState.value.groups.first().title)

        controller.renameGroup(groupId = "tg_new", newTitle = "Backend v2", expectedRevision = 1L)
        advanceUntilIdle()
        assertEquals("Backend v2", controller.groupsState.value.groups.first().title)

        controller.forceStopMember(threadId = "thr_remote", machineId = "node_remote", ownerMachine = "node_local")
        advanceUntilIdle()
        val forceStopReq = rpc.rpcCalls.last().params.getJSONObject("request")
        assertEquals("force_stop", forceStopReq.getString("op"))
        assertEquals("node_remote", forceStopReq.getJSONObject("input").getString("host"))

        controller.deleteGroup(groupId = "tg_new", expectedRevision = 2L)
        advanceUntilIdle()
        assertTrue(controller.groupsState.value.groups.isEmpty())

        // Verify subId isolation & multi-page cursor merge on HostFrame::ThreadGroups.
        val groupsSubId = rpc.subscriptions[0].subId
        val attentionSubId = rpc.subscriptions[1].subId
        assertFalse(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "thread_groups")
                    .put("subId", "foreign_sub")
                    .put("groups", JSONArray()),
            ),
        )
        assertTrue(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "thread_groups")
                    .put("subId", groupsSubId)
                    .put("hasMore", true)
                    .put("nextCursor", "cur_p2")
                    .put(
                        "groups",
                        JSONArray().put(
                            JSONObject()
                                .put("groupId", "tg_p1")
                                .put("title", "Page 1")
                                .put("ownerMachine", "node_local")
                                .put("createdBy", "person")
                                .put("rollbackOnEmpty", false)
                                .put("position", 0)
                                .put("revision", 1)
                                .put("createdAt", "2026-12-22T00:00:00Z")
                                .put("updatedAt", "2026-12-22T00:00:00Z")
                                .put("members", JSONArray()),
                        ),
                    ),
            ),
        )
        assertTrue(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "thread_groups")
                    .put("subId", groupsSubId)
                    .put("cursor", "cur_p2")
                    .put("hasMore", false)
                    .put(
                        "groups",
                        JSONArray().put(
                            JSONObject()
                                .put("groupId", "tg_p2")
                                .put("title", "Page 2")
                                .put("ownerMachine", "node_local")
                                .put("createdBy", "person")
                                .put("rollbackOnEmpty", false)
                                .put("position", 1)
                                .put("revision", 1)
                                .put("createdAt", "2026-12-22T00:01:00Z")
                                .put("updatedAt", "2026-12-22T00:01:00Z")
                                .put("members", JSONArray()),
                        ),
                    ),
            ),
        )
        assertEquals(listOf("tg_p1", "tg_p2"), controller.groupsState.value.groups.map { it.groupId })

        // Gap-only attention frame must advance lastSequence past gap.to and reject foreign subId.
        assertFalse(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "attention")
                    .put("subId", "foreign_att")
                    .put("events", JSONArray()),
            ),
        )
        assertTrue(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "attention")
                    .put("subId", attentionSubId)
                    .put("gap", JSONObject().put("from", 1).put("to", 5))
                    .put("events", JSONArray()),
            ),
        )
        assertEquals(5L, controller.attentionState.value.lastSequence)
        assertNotNull(controller.attentionState.value.gap)
        controller.dismissAttentionGap()
        assertNull(controller.attentionState.value.gap)

        assertTrue(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "attention")
                    .put("subId", attentionSubId)
                    .put(
                        "events",
                        JSONArray().put(
                            JSONObject()
                                .put("botId", "bot_qa")
                                .put("threadId", "thr_qa")
                                .put("eventId", "evt_1")
                                .put("sequence", 7)
                                .put("kind", "question")
                                .put("generation", 1)
                                .put("occurredAt", "2026-12-22T01:00:00Z")
                                .put("botName", "QA Bot"),
                        ),
                    ),
            ),
        )
        assertEquals(1, controller.attentionState.value.events.size)
        assertEquals(7L, controller.attentionState.value.lastSequence)

        controller.stop()
        assertEquals(2, rpc.unsubscriptions.size)
    }

    @Test
    fun threadGroupsAndLiveAttentionComposeRenderEnAndKo() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val rpc = RecordingLiveViewRpc(dispatcher) { _, _, _, _ -> CoreValueResult.Success("{}") }
        val controller = ThreadGroupsAndAttentionController(rpc, "env_1", this)
        controller.onHostFrame(
            JSONObject()
                .put("type", "thread_groups")
                .put("subId", "s1")
                .put(
                    "groups",
                    JSONArray().put(
                        JSONObject()
                            .put("groupId", "tg_ui")
                            .put("title", "Mobile Wave")
                            .put("ownerMachine", "node_1")
                            .put("createdBy", "person")
                            .put("rollbackOnEmpty", false)
                            .put("position", 0)
                            .put("revision", 1)
                            .put("createdAt", "2026-12-22T00:00:00Z")
                            .put("updatedAt", "2026-12-22T00:00:00Z")
                            .put(
                                "members",
                                JSONArray().put(
                                    JSONObject()
                                        .put("machineId", "node_1")
                                        .put("threadId", "thr_live")
                                        .put("role", "member"),
                                ),
                            ),
                    ),
                ),
        )
        controller.onHostFrame(
            JSONObject()
                .put("type", "attention")
                .put("subId", "s2")
                .put(
                    "events",
                    JSONArray().put(
                        JSONObject()
                            .put("botId", "bot_1")
                            .put("threadId", "thr_live")
                            .put("eventId", "evt_live")
                            .put("sequence", 1)
                            .put("kind", "approval")
                            .put("generation", 1)
                            .put("occurredAt", "2026-12-22T00:00:00Z")
                            .put("botName", "Release Bot"),
                    ),
                ),
        )
        val cards = listOf(ThreadGroupCardInfo("thr_live", "node_1", "Ship Beta .20", "running", needsYou = true, openPrCount = 2))

        val enTexts = composeAndCollectTexts {
            LiveAttentionStrip(state = controller.attentionState.value, onOpenThread = {}, onDismissEvent = {})
            ThreadGroupsSection(
                state = controller.groupsState.value,
                cards = cards,
                onOpenThread = {},
                onToggleCollapse = {},
                onToggleBoard = {},
                onCreateGroup = { _ -> },
                onRenameGroup = { _, _, _ -> },
                onMoveGroup = { _, _ -> },
                onDeleteGroup = { _, _ -> },
                onForceStop = { _, _, _ -> },
            )
        }
        assertTrue("Expected EN Thread groups in $enTexts", enTexts.any { it.contains("Thread groups") })
        assertTrue("Expected EN Release Bot in $enTexts", enTexts.any { it.contains("Release Bot") })

        Locale.setDefault(Locale.KOREA)
        val koTexts = composeAndCollectTexts {
            LiveAttentionStrip(state = controller.attentionState.value, onOpenThread = {}, onDismissEvent = {})
            ThreadGroupsSection(
                state = controller.groupsState.value,
                cards = cards,
                onOpenThread = {},
                onToggleCollapse = {},
                onToggleBoard = {},
                onCreateGroup = { _ -> },
                onRenameGroup = { _, _, _ -> },
                onMoveGroup = { _, _ -> },
                onDeleteGroup = { _, _ -> },
                onForceStop = { _, _, _ -> },
            )
        }
        assertTrue("Expected KO 스레드 그룹 in $koTexts", koTexts.any { it.contains("스레드 그룹") })
    }

    // ---- U-P0-8 (15 Dead RPC Wrappers) + U-P1-6 (7 Phone-Allowed Unwired RPCs) ----

    @Test
    fun threadExtendedControlsWiresCheckpointsHooksBranchForkApprovalLocateAndP1Rpcs() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val extOps = FakeExtendedOpsClient()
        val extActions = FakeThreadExtendedActions()
        val validIconHash = "0123456789abcdef".repeat(4)
        val rpc = RecordingLiveViewRpc(dispatcher) { _, method, _, _ ->
            when (method) {
                "artifact_render_open" -> CoreValueResult.Success(
                    JSONObject().put(
                        "artifactRender",
                        JSONObject()
                            .put("renderUrl", "/api/artifacts/render/tok_1/index.html")
                            .put("expiresAt", 1799999999000L)
                            .put("artifactId", "art_${"a".repeat(32)}")
                            .put("version", 2)
                            .put("versionId", "artv_${"b".repeat(32)}")
                            .put("contentSha256", validIconHash)
                            .put("frameGeneration", 1),
                    ).toString(),
                )
                "list_desktop_apps" -> CoreValueResult.Success(
                    JSONObject().put(
                        "desktopApps",
                        JSONObject()
                            .put("platform", "macos")
                            .put("computerUseEnabled", true)
                            .put("windowTitlesAvailable", true)
                            .put(
                                "apps",
                                JSONArray().put(
                                    JSONObject()
                                        .put("id", "com.apple.Safari")
                                        .put("name", "Safari")
                                        .put("running", true)
                                        .put("frontmost", true)
                                        .put("installed", true)
                                        .put("alwaysAllowed", false),
                                ),
                            ),
                    ).toString(),
                )
                "surface_icon_url" -> CoreValueResult.Success(
                    JSONObject().put(
                        "assetUrl",
                        JSONObject()
                            .put("relativeUrl", "/api/assets/tok_icon/icon.png")
                            .put("expiresAt", 1799999999000L),
                    ).toString(),
                )
                else -> CoreValueResult.Failure("unexpected $method")
            }
        }

        // Fail-closed surface_icon_url & artifactId validation.
        assertNull(ThreadExtendedControlsCodec.surfaceIconUrlParams("not_a_sha256"))
        assertNotNull(ThreadExtendedControlsCodec.surfaceIconUrlParams(validIconHash))
        assertNull(ThreadExtendedControlsCodec.artifactRenderOpenParams("bad_artifact_id"))

        // ArtifactRenderOpen must send shell.kind = "mobile" without origin.
        val artifactParams = ThreadExtendedControlsCodec.artifactRenderOpenParams("art_${"a".repeat(32)}", version = 2, storageBridge = true)
        assertNotNull(artifactParams)
        assertEquals("mobile", artifactParams!!.getJSONObject("shell").getString("kind"))
        assertFalse(artifactParams.getJSONObject("shell").has("origin"))

        var openedForkId: String? = null
        val controller = ThreadExtendedControlsController(
            threadId = "env_1::thr_42",
            environmentId = "env_1",
            extendedOps = extOps,
            extendedActions = extActions,
            liveRpc = rpc,
            scope = this,
            onOpenThread = { openedForkId = it },
        )

        controller.previewCheckpointRestore("turn:3")
        advanceUntilIdle()
        assertEquals("a".repeat(64), controller.state.value.checkpointPlan?.planHash)
        assertEquals("turn:3", controller.state.value.plannedCheckpointId)

        // Confirming a different checkpointId than the previewed plan must fail closed.
        controller.confirmCheckpointRestore("turn:4")
        advanceUntilIdle()
        assertNotNull(controller.state.value.errorMessage)
        assertFalse(extOps.calls.any { it.startsWith("checkpoint_restore:") && it.contains(":false:") })

        controller.confirmCheckpointRestore("turn:3")
        advanceUntilIdle()
        assertEquals("c".repeat(64), controller.state.value.lastRedoId)

        controller.redoLastCheckpoint()
        advanceUntilIdle()

        controller.loadCodexHooks()
        advanceUntilIdle()
        assertEquals(2, controller.state.value.codexHooks.size)
        assertEquals("preToolUse (Bash)", controller.state.value.codexHooks.first().displayName)
        // Managed hook toggle must fail closed without dispatching update RPC.
        controller.toggleCodexHook("codex_hook_managed", enabled = false)
        advanceUntilIdle()
        assertNotNull(controller.state.value.errorMessage)
        assertFalse(extOps.calls.any { it == "codex_hooks:Update" })
        controller.toggleCodexHook("codex_hook_lint", enabled = false)
        advanceUntilIdle()

        controller.rewindBranch("run_5", "Updated prompt")
        controller.preCompactFork()
        controller.sendChatApproval(
            text = "Approved",
            binding = ChatApprovalBinding("req_1", "hash_1", 2L, 1799999999000L),
        )
        controller.locateThread()
        advanceUntilIdle()
        assertEquals("node_mac_studio", controller.state.value.locatedMachine?.machineNodeId)
        controller.openLocatedMachine()
        advanceUntilIdle()

        controller.openArtifactRender("art_${"a".repeat(32)}", version = 2)
        controller.loadDesktopApps()
        controller.resolveSurfaceIconUrl(validIconHash)
        advanceUntilIdle()

        assertEquals("env_1::thr_forked_99", openedForkId)
        assertEquals("/api/artifacts/render/tok_1/index.html", controller.state.value.lastArtifactRender?.renderUrl)
        assertEquals(1, controller.state.value.desktopApps.size)
        assertEquals("/api/assets/tok_icon/icon.png", controller.state.value.resolvedSurfaceIcons[validIconHash])
        assertTrue(extOps.calls.any { it.startsWith("checkpoint_restore:") && it.contains(":true:") })
        assertTrue(extOps.calls.any { it.startsWith("checkpoint_restore:") && it.contains(":false:") })
        assertTrue(extOps.calls.any { it.startsWith("checkpoint_redo:") })
        assertTrue(extOps.calls.any { it == "codex_hooks:List" })
        assertTrue(extOps.calls.any { it == "codex_hooks:Update" })
        assertTrue(extOps.calls.any { it.startsWith("locate_thread:") })
        assertTrue(extOps.calls.any { it.startsWith("open_machine:node_mac_studio") })
        assertTrue(extActions.calls.any { it.startsWith("rewind_branch:") })
        assertTrue(extActions.calls.any { it.startsWith("pre_compact_fork:") })
        assertTrue(extActions.calls.any { it.startsWith("send_chat_approval:") })

        val uiTexts = composeAndCollectTexts {
            ThreadExtendedControlsUi(
                state = controller.state.value,
                onPreviewCheckpoint = {},
                onConfirmCheckpoint = {},
                onRedoCheckpoint = {},
                onRefreshHooks = {},
                onToggleHook = { _, _ -> },
                onRewindBranch = { _, _ -> },
                onPreCompactFork = {},
                onSendChatApproval = { _, _ -> },
                onLocateThread = {},
                onOpenLocatedMachine = {},
                onLoadDesktopApps = {},
            )
        }
        assertTrue("Expected checkpoint label in $uiTexts", uiTexts.any { it.contains("Checkpoint", ignoreCase = true) })
    }

    @Test
    fun botWorkStallAndBotApiReadOnlyControllerAndUiWorkInEnAndKo() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val extActions = FakeThreadExtendedActions()
        val rpc = RecordingLiveViewRpc(dispatcher) { _, method, params, _ ->
            when (method) {
                "list_bot_work" -> CoreValueResult.Success(
                    JSONObject().put(
                        "botWork",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("workKey", "nightly_indexer")
                                    .put("threadId", "thr_w1")
                                    .put("title", "Nightly indexer")
                                    .put("state", "no_progress")
                                    .put("since", "2026-12-22T00:00:00Z"),
                            )
                            .put(
                                JSONObject()
                                    .put("workKey", "no_run_id_row")
                                    .put("threadId", "thr_w2")
                                    .put("title", "Stalled without runId")
                                    .put("state", "no_progress")
                                    .put("since", "2026-12-22T00:05:00Z"),
                            )
                            .put(
                                JSONObject()
                                    .put("workKey", "healthy_row")
                                    .put("threadId", "thr_w3")
                                    .put("title", "Healthy worker")
                                    .put("state", "working")
                                    .put("since", "2026-12-22T00:10:00Z"),
                            ),
                    ).toString(),
                )
                "bot_api" -> {
                    val op = params.getJSONObject("request").getString("op")
                    when (op) {
                        "status" -> CoreValueResult.Success(
                            JSONObject().put(
                                "botApi",
                                JSONObject()
                                    .put("kind", "status")
                                    .put(
                                        "status",
                                        JSONObject()
                                            .put("botId", "bot_1")
                                            .put("enabled", true)
                                            .put("keyHint", "gbak_9f2a")
                                            .put("keyGeneration", 4)
                                            .put("actsAsOwner", false)
                                            .put("permissionVersion", 1)
                                            .put("path", "/v1/bots/bot_1/messages"),
                                    ),
                            ).toString(),
                        )
                        "list_attempts" -> CoreValueResult.Success(
                            JSONObject().put(
                                "botApi",
                                JSONObject()
                                    .put("kind", "attempts")
                                    .put("botId", "bot_1")
                                    .put(
                                        "attempts",
                                        JSONArray().put(
                                            JSONObject()
                                                .put("at", "2026-12-22T01:00:00Z")
                                                .put("firstAt", "2026-12-22T01:00:00Z")
                                                .put("status", 200)
                                                .put("code", "ok")
                                                .put("asOwner", false)
                                                .put("preview", "Check build")
                                                .put("count", 1),
                                        ),
                                    ),
                            ).toString(),
                        )
                        else -> CoreValueResult.Failure("Write op $op forbidden on phone")
                    }
                }
                else -> CoreValueResult.Failure("unexpected $method")
            }
        }

        // Verify BotApi read-only codec only emits status / list_attempts.
        assertEquals("status", BotWorkStallAndApiCodec.botApiStatusParams("bot_1")!!.getJSONObject("request").getString("op"))
        assertEquals("list_attempts", BotWorkStallAndApiCodec.botApiListAttemptsParams("bot_1")!!.getJSONObject("request").getString("op"))

        val controller = BotWorkStallAndApiController(
            botId = "bot_1",
            environmentId = "env_1",
            extendedActions = extActions,
            liveRpc = rpc,
            scope = this,
            runIdLookup = { tid -> if (tid == "thr_w1") "run_w1" else null },
        )
        controller.refreshAll()
        advanceUntilIdle()
        assertEquals(2, controller.state.value.stalledItems.size)
        assertEquals("run_w1", controller.state.value.stalledItems[0].runId)
        assertNull(controller.state.value.stalledItems[1].runId)
        assertEquals("gbak_9f2a", controller.state.value.apiStatus?.keyHint)
        assertEquals(1, controller.state.value.apiAttempts.size)

        // Row without runId must not fire RPC and must surface error cleanly.
        controller.stopStalledWork(controller.state.value.stalledItems[1])
        advanceUntilIdle()
        assertNotNull(controller.state.value.errorMessage)
        assertTrue(extActions.calls.isEmpty())

        val item = controller.state.value.stalledItems.first()
        controller.waitOnStalledWork(item)
        advanceUntilIdle()
        controller.stopStalledWork(item)
        advanceUntilIdle()
        assertTrue(extActions.calls.any { it.startsWith("work_stall_wait:thr_w1:run_w1") })
        assertTrue(extActions.calls.any { it.startsWith("work_stall_stop:thr_w1:run_w1") })

        val enTexts = composeAndCollectTexts {
            BotWorkStallAndApiUi(
                state = controller.state.value,
                onRefresh = {},
                onWaitStall = {},
                onStopStall = {},
            )
        }
        assertTrue("Expected keyHint in $enTexts", enTexts.any { it.contains("gbak_9f2a") })

        Locale.setDefault(Locale.KOREA)
        val koTexts = composeAndCollectTexts {
            BotWorkStallAndApiUi(
                state = controller.state.value,
                onRefresh = {},
                onWaitStall = {},
                onStopStall = {},
            )
        }
        assertTrue("Expected KO Bot API label in $koTexts", koTexts.any { it.contains("봇 API") || it.contains("외부 API") })
    }

    @Test
    fun hostStorageCleanupAndDevImportControllerWiresAllStorageAndP1Rpcs() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val extOps = FakeExtendedOpsClient()
        val rpc = RecordingLiveViewRpc(dispatcher) { _, method, _, _ ->
            when (method) {
                "import_from_dev" -> CoreValueResult.Success(
                    JSONObject().put(
                        "devImport",
                        JSONObject()
                            .put("settings", "imported")
                            .put("providerInstances", "imported")
                            .put("providerInstancesImported", 3)
                            .put("projects", "skipped_existing")
                            .put("projectsImported", 0)
                            .put("projectsSkipped", 2)
                            .put("approvedSetupScripts", "not_found")
                            .put("approvedSetupScriptsImported", 0),
                    ).toString(),
                )
                "dismiss_dev_import_offer" -> CoreValueResult.Success("{}")
                "open_project_folder" -> CoreValueResult.Success("{}")
                else -> CoreValueResult.Failure("unexpected $method")
            }
        }

        // open_project_folder must NEVER attach machine on phone (phone_policy.rs:512).
        val openFolderParams = HostStorageCleanupCodec.openProjectFolderParams("/Users/jun/Developer/goat")
        assertNotNull(openFolderParams)
        assertEquals("/Users/jun/Developer/goat", openFolderParams!!.getString("workspaceRoot"))
        assertFalse(openFolderParams.has("machine"))

        val controller = HostStorageCleanupController(
            environmentId = "env_local",
            extendedOps = extOps,
            liveRpc = rpc,
            scope = this,
        )
        controller.startSubscription()
        assertEquals(listOf("subscribe_storage_cleanup"), rpc.subscriptions.map { it.topic })

        // Foreign subId storage_cleanup_report must be ignored.
        assertFalse(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "storage_cleanup_report")
                    .put("subId", "foreign_cleanup_sub")
                    .put(
                        "report",
                        JSONObject()
                            .put("trigger", "manual")
                            .put("startedAt", "2026-12-22T00:00:00Z")
                            .put("finishedAt", "2026-12-22T00:01:00Z")
                            .put("counts", JSONObject().put("removed", 99).put("kept", 0).put("failed", 0))
                            .put("omittedCount", 0)
                            .put("bytesFreed", 999L)
                            .put("entries", JSONArray()),
                    ),
            ),
        )
        assertNull(controller.state.value.latestReport)

        assertTrue(
            controller.onHostFrame(
                JSONObject()
                    .put("type", "storage_cleanup_report")
                    .put("subId", rpc.subscriptions.first().subId)
                    .put(
                        "report",
                        JSONObject()
                            .put("trigger", "manual")
                            .put("startedAt", "2026-12-22T00:00:00Z")
                            .put("finishedAt", "2026-12-22T00:01:00Z")
                            .put("counts", JSONObject().put("removed", 4).put("kept", 2).put("failed", 0))
                            .put("omittedCount", 0)
                            .put("bytesFreed", 1048576L)
                            .put("entries", JSONArray()),
                    ),
            ),
        )
        assertEquals(4L, controller.state.value.latestReport?.removedCount)
        assertEquals(1048576L, controller.state.value.latestReport?.bytesFreed)

        controller.runCleanup(background = true)
        controller.removeWorktree(WorktreeRemoveTarget.Thread("env_local::thr_wt"), force = false, deleteBranch = true)
        controller.cancelProjectClone("clone_99")
        controller.openMachine("node_mac", "Mac Studio")
        controller.importFromDev()
        controller.dismissDevImportOffer()
        controller.openProjectFolder("/Users/jun/Developer/goat")
        advanceUntilIdle()

        assertEquals("cln_run_1", controller.state.value.activeRun?.runId)
        assertTrue(extOps.calls.contains("run_storage_cleanup:true"))
        assertTrue(extOps.calls.any { it.startsWith("remove_worktree:") })
        assertTrue(extOps.calls.contains("cancel_project_clone:clone_99"))
        assertTrue(extOps.calls.contains("open_machine:node_mac:Mac Studio"))
        assertEquals(3, controller.state.value.devImportReport?.providerInstancesImported)
        assertTrue(controller.state.value.devImportDismissed)
        assertEquals(
            listOf("import_from_dev", "dismiss_dev_import_offer", "open_project_folder"),
            rpc.rpcCalls.map { it.method },
        )

        controller.stopSubscription()
        assertEquals(1, rpc.unsubscriptions.size)

        val enTexts = composeAndCollectTexts {
            HostStorageCleanupUi(
                state = controller.state.value,
                worktrees = listOf(WorktreeRemovalCandidate("thr_wt", "feat/old", "/tmp/wt")),
                activeClones = listOf(ActiveProjectCloneItem("clone_99", "goat-si/goat")),
                devImportAvailable = true,
                projectRootPath = "/Users/jun/Developer/goat",
                onRunCleanup = {},
                onRemoveWorktree = { _, _, _ -> },
                onCancelClone = {},
                onImportFromDev = {},
                onDismissDevImport = {},
                onOpenProjectFolder = {},
            )
        }
        assertTrue("Expected storage cleanup heading in $enTexts", enTexts.any { it.contains("Storage cleanup", ignoreCase = true) })

        Locale.setDefault(Locale.KOREA)
        val koTexts = composeAndCollectTexts {
            HostStorageCleanupUi(
                state = controller.state.value.copy(devImportDismissed = false),
                worktrees = listOf(WorktreeRemovalCandidate("thr_wt", "feat/old", "/tmp/wt")),
                activeClones = listOf(ActiveProjectCloneItem("clone_99", "goat-si/goat")),
                devImportAvailable = true,
                projectRootPath = "/Users/jun/Developer/goat",
                onRunCleanup = {},
                onRemoveWorktree = { _, _, _ -> },
                onCancelClone = {},
                onImportFromDev = {},
                onDismissDevImport = {},
                onOpenProjectFolder = {},
            )
        }
        assertTrue("Expected KO storage heading in $koTexts", koTexts.any { it.contains("스토리지 정리") })
        assertTrue("Expected KO Dev import heading in $koTexts", koTexts.any { it.contains("GOAT 2 (Dev)") })
    }

    @Test
    fun staleRevisionAndCancellationExceptionCleanupWorkAcrossControllers() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        // 1. Stale revision from update_group must NOT overwrite newer thread_groups snapshot.
        val staleRpc = RecordingLiveViewRpc(dispatcher) { _, method, _, _ ->
            if (method == "orchestration_change") {
                CoreValueResult.Success(
                    JSONObject().put(
                        "threadGroup",
                        JSONObject()
                            .put("groupId", "tg_rev")
                            .put("title", "Stale Title")
                            .put("ownerMachine", "node_1")
                            .put("createdBy", "person")
                            .put("rollbackOnEmpty", false)
                            .put("position", 0)
                            .put("revision", 2)
                            .put("createdAt", "2026-12-22T00:00:00Z")
                            .put("updatedAt", "2026-12-22T00:00:00Z")
                            .put("members", JSONArray()),
                    ).toString(),
                )
            } else {
                CoreValueResult.Success("{}")
            }
        }
        val groupCtrl = ThreadGroupsAndAttentionController(staleRpc, "env_1", this)
        groupCtrl.onHostFrame(
            JSONObject()
                .put("type", "thread_groups")
                .put("subId", "s_rev")
                .put(
                    "groups",
                    JSONArray().put(
                        JSONObject()
                            .put("groupId", "tg_rev")
                            .put("title", "Newer Title")
                            .put("ownerMachine", "node_1")
                            .put("createdBy", "person")
                            .put("rollbackOnEmpty", false)
                            .put("position", 0)
                            .put("revision", 5)
                            .put("createdAt", "2026-12-22T00:00:00Z")
                            .put("updatedAt", "2026-12-22T00:05:00Z")
                            .put("members", JSONArray()),
                    ),
                ),
        )
        groupCtrl.renameGroup("tg_rev", "Stale Title", expectedRevision = 1L)
        advanceUntilIdle()
        assertEquals("Newer Title", groupCtrl.groupsState.value.groups.first().title)
        assertTrue(groupCtrl.groupsState.value.busyGroupIds.isEmpty())

        // 2. CancellationException must clear busy/pending flags via finally across controllers.
        val cancellingRpc = object : LiveViewHostRpc {
            override val liveViewDispatcher: CoroutineDispatcher = dispatcher
            val gate = CompletableDeferred<Unit>()
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                gate.await()
                return CoreValueResult.Success("{}")
            }
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        }
        val recoveryCtrl = DeletedThreadRecoveryController(cancellingRpc, "env_1", this)
        recoveryCtrl.restore("rcpt_cancel")
        runCurrent() // Coroutine is now suspended inside performLiveViewRpc (mid-flight)
        assertNotNull(recoveryCtrl.state.value.pendingOp)
        recoveryCtrl.cancel()
        advanceUntilIdle()
        assertNull(recoveryCtrl.state.value.pendingOp)

        val cancellingActions = object : ThreadExtendedActionsClient {
            override suspend fun stopStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult {
                throw CancellationException("cancelled in test")
            }
        }
        val botCtrl = BotWorkStallAndApiController("bot_1", "env_1", cancellingActions, null, this)
        botCtrl.stopStalledWork(StalledBotWorkItem("wk", "thr_c", "run_c", "Stalled", "no_progress", "2026-12-22T00:00:00Z"))
        advanceUntilIdle()
        assertTrue(botCtrl.state.value.busyThreadIds.isEmpty())
    }
}
