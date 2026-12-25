package si.goat.mobile

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import androidx.core.app.RemoteInput
import androidx.test.core.app.ApplicationProvider
import android.text.SpannableString
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.core.push.NotificationBadgeSynchronizer
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.push.NotificationQuickActionBuilder
import si.goat.mobile.core.push.NotificationReplyActionReceiver
import si.goat.mobile.core.push.NotificationRequestKind
import si.goat.mobile.features.threads.NullableGuard
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.threads.ThreadControlWireCodec
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.WorkspaceRestoreMode
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadChromeSnapshot
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadShareComposerBridge
import si.goat.mobile.features.threads.detail.threadActionsMenuItems
import si.goat.mobile.features.threads.detail.threadHeaderActions
import si.goat.mobile.app.CutoverMigrationState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class WaveParityAndroid2Test {

    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        IncomingShareIntentInbox.clear()
        ThreadShareComposerBridge.clear()
        NotificationReplyActionReceiver.clearTestOverrides()
        NotificationBadgeSynchronizer.resetForTests(context)
    }

    @After
    fun tearDown() {
        IncomingShareIntentInbox.clear()
        ThreadShareComposerBridge.clear()
        NotificationReplyActionReceiver.clearTestOverrides()
        NotificationBadgeSynchronizer.resetForTests(context)
    }

    // ---- PAR-06: Android Share Intent Target (ACTION_SEND / ACTION_SEND_MULTIPLE) ----

    @Test
    fun par06_manifestDeclaresShareFiltersAndUnexportedNotificationReceiver() {
        val pm = context.packageManager
        val sendText = Intent(Intent.ACTION_SEND).apply { type = "text/plain" }
        val sendImage = Intent(Intent.ACTION_SEND).apply { type = "image/png" }
        val sendMultiText = Intent(Intent.ACTION_SEND_MULTIPLE).apply { type = "text/plain" }
        val sendMultiImage = Intent(Intent.ACTION_SEND_MULTIPLE).apply { type = "image/*" }

        assertTrue(pm.queryIntentActivities(sendText, 0).any { it.activityInfo.name.endsWith("MainActivity") })
        assertTrue(pm.queryIntentActivities(sendImage, 0).any { it.activityInfo.name.endsWith("MainActivity") })
        assertTrue(pm.queryIntentActivities(sendMultiText, 0).any { it.activityInfo.name.endsWith("MainActivity") })
        assertTrue(pm.queryIntentActivities(sendMultiImage, 0).any { it.activityInfo.name.endsWith("MainActivity") })

        val receiverComponent = ComponentName(context, NotificationReplyActionReceiver::class.java)
        val receiverInfo = pm.getReceiverInfo(receiverComponent, PackageManager.GET_META_DATA)
        assertFalse("NotificationReplyActionReceiver must not be exported", receiverInfo.exported)
    }

    @Test
    fun par06_validatesUrisMimesTextSafetyAndBudgetsStrictly() {
        val pkg = context.packageName
        val uris = arrayListOf(
            Uri.parse("file:///etc/passwd"),
            Uri.parse("content://$pkg.bot-library/secret.db"),
            Uri.parse("content://$pkg.richcontent.files/private.txt"),
            Uri.parse("content://com.example.gallery/media/image1.png"),
            Uri.parse("content://com.example.files/evil.apk"),
            Uri.parse("content://com.example.files/oversize.bin"),
            Uri.parse("content://com.example.files/doc2.pdf"),
        )
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "*/*"
            putExtra(Intent.EXTRA_SUBJECT, "Release notes")
            putExtra(Intent.EXTRA_TEXT, "Check https://goat.si/pr/42\u0000now")
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
        }
        val validated = ShareIntentIntake.validateIntent(
            context = context,
            intent = intent,
            mimeResolver = { uri ->
                when (uri.lastPathSegment) {
                    "image1.png" -> "image/png"
                    "evil.apk" -> "application/vnd.android.package-archive"
                    "oversize.bin" -> "application/octet-stream"
                    "doc2.pdf" -> "application/pdf"
                    else -> null
                }
            },
            metadataResolver = { uri ->
                when (uri.lastPathSegment) {
                    "image1.png" -> "image1.png" to 1024L
                    "evil.apk" -> "evil.apk" to 2048L
                    "oversize.bin" -> "oversize.bin" to (ShareIntentIntake.MAX_FILE_BYTES + 1L)
                    "doc2.pdf" -> "doc2.pdf" to 4096L
                    else -> "file" to 100L
                }
            },
        )
        assertNotNull(validated)
        requireNotNull(validated)
        assertEquals("Release notes\nCheck https://goat.si/pr/42now", validated.text)
        assertEquals(2, validated.attachments.size)
        assertEquals("image1.png", validated.attachments[0].name)
        assertEquals("image/png", validated.attachments[0].mimeType)
        assertEquals("doc2.pdf", validated.attachments[1].name)
        assertEquals("application/pdf", validated.attachments[1].mimeType)
        assertTrue(validated.warnings.isNotEmpty())
    }

    @Test
    fun par06_rejectsUnsafeSchemeOnlyTextAndEnforcesCountAndTotalByteBudgets() {
        val jsIntent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, "javascript:alert(1)")
        }
        assertNull(ShareIntentIntake.validateIntent(context, jsIntent))

        val manyUris = ArrayList((1..15).map { idx -> Uri.parse("content://com.example.photos/img-$idx.jpg") })
        val batchIntent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "image/jpeg"
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, manyUris)
        }
        val validated = ShareIntentIntake.validateIntent(
            context = context,
            intent = batchIntent,
            mimeResolver = { "image/jpeg" },
            metadataResolver = { uri -> (uri.lastPathSegment ?: "img.jpg") to (8L * 1024L * 1024L) },
        )
        assertNotNull(validated)
        requireNotNull(validated)
        // 50 MB total budget / 8 MB per file => at most 6 files (48 MB), and always <= MAX_ATTACHMENTS (10)
        assertEquals(6, validated.attachments.size)
        assertTrue(validated.warnings.any { it.contains("size", ignoreCase = true) || it.contains("limit", ignoreCase = true) })
    }

    @Test
    fun par06_routesToActiveThreadComposerOrSanitizedNewTaskSheet() {
        val draftStore = ThreadDraftStore()
        val activeRef = GoatThreadRef(environmentId = "env-1", threadId = "thr-42")
        val threadKey = "env-1::thr-42"
        val shareIntent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, "Investigate failing build https://ci.goat.si/1")
            putExtra(Intent.EXTRA_STREAM, Uri.parse("content://com.example.media/log.txt"))
        }

        // 1. Active thread open -> routes directly into thread composer draft store without polluting New Task inbox.
        val routedToThread = ShareIntentIntake.routeShareIntent(
            context = context,
            intent = shareIntent,
            activeThreadRef = activeRef,
            threadKeyResolver = { env, tid -> "$env::$tid" },
            draftStore = draftStore,
            mimeResolver = { "text/plain" },
            metadataResolver = { "log.txt" to 512L },
        )
        assertEquals(ShareIntentIntake.RouteDestination.ACTIVE_THREAD_COMPOSER, routedToThread)
        val entry = draftStore.get(threadKey)
        assertTrue(entry.draftText.contains("Investigate failing build"))
        assertEquals(1, entry.attachments.size)
        assertEquals("log.txt", entry.attachments.single().name)
        assertTrue(IncomingShareIntentInbox.pending().isEmpty())

        // 2. No active thread -> sanitizes intent and routes to New Task inbox.
        val routedToNewTask = ShareIntentIntake.routeShareIntent(
            context = context,
            intent = shareIntent,
            activeThreadRef = null,
            threadKeyResolver = { env, tid -> "$env::$tid" },
            draftStore = draftStore,
            mimeResolver = { "text/plain" },
            metadataResolver = { "log.txt" to 512L },
        )
        assertEquals(ShareIntentIntake.RouteDestination.NEW_TASK_SHEET, routedToNewTask)
        val pending = IncomingShareIntentInbox.pending()
        assertEquals(1, pending.size)
        assertEquals("Investigate failing build https://ci.goat.si/1", pending.single().text)
        assertEquals(1, pending.single().attachments.size)
    }

    // ---- PAR-07: All 16 Closed-Schema Thread Worktree, Goal & Queue Control RPCs ----

    private fun connectedClient(): Pair<FakeNativeClientBridge, LiveGoatCoreClient> {
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { sent ->
                when (sent.method) {
                    "get_turn_item" -> true to """{"item":{"id":"item-1","kind":"message","text":"detail"}}"""
                    else -> true to """{"ok":true}"""
                }
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = Dispatchers.Unconfined,
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        return bridge to client
    }

    @Test
    fun par07_allSixteenClosedSchemaRpcsMatchContractFixturesAndWireThroughLiveClient() = runBlocking {
        val (bridge, client) = connectedClient()
        val ops = resolveThreadControlOperationsClient(client)
        assertNotNull("LiveGoatCoreClient must resolve ThreadControlOperationsClient", ops)
        requireNotNull(ops)

        val scopedThread = "env-1::thr-1"
        val validDigest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

        assertEquals(CoreActionResult.Accepted, ops.goalControl(scopedThread, GoalControlAction.PAUSE))
        assertEquals(CoreActionResult.Accepted, ops.persistenceControl(scopedThread, PersistenceControlAction.PAUSE, "run-1"))
        assertEquals(CoreActionResult.Accepted, ops.mergeBack(scopedThread, "origin-1", runId = "run-9"))
        assertEquals(CoreActionResult.Accepted, ops.restoreThreadWorkspace(scopedThread, WorkspaceRestoreMode.RESTORE))
        assertEquals(
            CoreActionResult.Accepted,
            ops.changeThreadWorkspace(
                threadId = scopedThread,
                workspaceStrategy = ThreadWorkspaceStrategy.Root(),
                expectedBranch = NullableGuard.Present(null),
            ),
        )
        assertEquals(CoreActionResult.Accepted, ops.reorderQueuedInputs(scopedThread, listOf("in-2", "in-1"), expectedQueueRevision = 7L))
        assertEquals(CoreActionResult.Accepted, ops.promoteQueuedToSteer(scopedThread, "in-2"))
        assertEquals(CoreActionResult.Accepted, ops.stopHeldTurn(scopedThread, "turn-1"))
        assertEquals(CoreActionResult.Accepted, ops.revertCheckpoint(scopedThread, restoreFiles = true, turn = 1, undo = false))
        assertEquals(CoreActionResult.Accepted, ops.revertCheckpoint(scopedThread, restoreFiles = true, turn = null, undo = true))
        assertEquals(CoreActionResult.Accepted, ops.approveWorktreeScript(scopedThread, "prep-1", validDigest))
        assertEquals(CoreActionResult.Accepted, ops.resyncItem("env-1", "sub-1", "item-1"))
        assertEquals(CoreActionResult.Accepted, ops.editQueuedInput(scopedThread, "in-1", "updated prompt", expectedQueueRevision = 8L))
        assertEquals(CoreActionResult.Accepted, ops.resumeQueue(scopedThread, expectedQueueRevision = 9L))
        assertEquals(
            CoreActionResult.Accepted,
            ops.stopAgents(
                scopedThread,
                listOf(
                    StopAgentTargetSpec.Thread(threadId = "child-1", expectedRunId = "run-c1"),
                    StopAgentTargetSpec.Native(driver = "claudeAgent", subagentId = "sub-1", expectedRunId = "run-p1"),
                ),
            ),
        )
        val itemRes = ops.getTurnItem(scopedThread, "item-1", runId = "run-2")
        assertTrue(itemRes is CoreValueResult.Success)
        assertEquals(CoreActionResult.Accepted, ops.setMachineInterest("env-1", "remote-node", "Mac", MachineInterestLevel.VISIBLE))

        val rpcsByMethod = bridge.sentRpcs.groupBy { it.method }

        // 1. goal_control
        val goalJson = JSONObject(rpcsByMethod.getValue("goal_control").single().paramsJson)
        assertEquals(setOf("threadId", "action"), goalJson.keys().asSequence().toSet())
        assertEquals("thr-1", goalJson.getString("threadId"))
        assertEquals("pause", goalJson.getString("action"))

        // 2. persistence_control
        val persistJson = JSONObject(rpcsByMethod.getValue("persistence_control").single().paramsJson)
        assertEquals(setOf("threadId", "action", "expectedRunId"), persistJson.keys().asSequence().toSet())
        assertEquals("pause", persistJson.getString("action"))
        assertEquals("run-1", persistJson.getString("expectedRunId"))

        // 3. merge_back
        val mergeJson = JSONObject(rpcsByMethod.getValue("merge_back").single().paramsJson)
        assertEquals(setOf("threadId", "targetThreadId", "runId"), mergeJson.keys().asSequence().toSet())
        assertEquals("origin-1", mergeJson.getString("targetThreadId"))
        assertEquals("run-9", mergeJson.getString("runId"))

        // 4. restore_thread_workspace
        val restoreJson = JSONObject(rpcsByMethod.getValue("restore_thread_workspace").single().paramsJson)
        assertEquals(setOf("threadId", "mode"), restoreJson.keys().asSequence().toSet())
        assertEquals("restore", restoreJson.getString("mode"))

        // 5. change_thread_workspace
        val changeWsJson = JSONObject(rpcsByMethod.getValue("change_thread_workspace").single().paramsJson)
        assertEquals(setOf("threadId", "workspaceStrategy", "expectedBranch"), changeWsJson.keys().asSequence().toSet())
        assertEquals("root", changeWsJson.getJSONObject("workspaceStrategy").getString("type"))
        assertTrue(changeWsJson.isNull("expectedBranch"))

        // 6. reorder_queued
        val reorderJson = JSONObject(rpcsByMethod.getValue("reorder_queued").single().paramsJson)
        assertEquals(setOf("threadId", "inputIds", "expectedQueueRevision"), reorderJson.keys().asSequence().toSet())
        assertEquals(listOf("in-2", "in-1"), (0 until reorderJson.getJSONArray("inputIds").length()).map { reorderJson.getJSONArray("inputIds").getString(it) })
        assertEquals(7L, reorderJson.getLong("expectedQueueRevision"))

        // 7. promote_to_steer
        val promoteJson = JSONObject(rpcsByMethod.getValue("promote_to_steer").single().paramsJson)
        assertEquals(setOf("threadId", "inputId"), promoteJson.keys().asSequence().toSet())
        assertEquals("in-2", promoteJson.getString("inputId"))

        // 8. stop_held_turn
        val heldJson = JSONObject(rpcsByMethod.getValue("stop_held_turn").single().paramsJson)
        assertEquals(setOf("threadId", "nativeTurnId"), heldJson.keys().asSequence().toSet())
        assertEquals("turn-1", heldJson.getString("nativeTurnId"))

        // 9. revert_checkpoint (turn + undo)
        val revertCalls = rpcsByMethod.getValue("revert_checkpoint")
        assertEquals(2, revertCalls.size)
        val revertTurn = JSONObject(revertCalls[0].paramsJson)
        assertEquals(setOf("threadId", "turn", "restoreFiles"), revertTurn.keys().asSequence().toSet())
        assertEquals(1, revertTurn.getInt("turn"))
        assertTrue(revertTurn.getBoolean("restoreFiles"))
        val revertUndo = JSONObject(revertCalls[1].paramsJson)
        assertEquals(setOf("threadId", "restoreFiles", "undo"), revertUndo.keys().asSequence().toSet())
        assertTrue(revertUndo.getBoolean("undo"))

        // 10. approve_worktree_script
        val approveScriptJson = JSONObject(rpcsByMethod.getValue("approve_worktree_script").single().paramsJson)
        assertEquals(setOf("threadId", "expectedRunId", "expectedDigest"), approveScriptJson.keys().asSequence().toSet())
        assertEquals("prep-1", approveScriptJson.getString("expectedRunId"))
        assertEquals(validDigest, approveScriptJson.getString("expectedDigest"))

        // 11. resync_item (fire-and-forget frame, NOT RPC)
        val resyncFrames = bridge.sentRawTextFrames.map { JSONObject(it.second) }.filter { it.optString("type") == "resync_item" }
        assertEquals(1, resyncFrames.size)
        assertEquals(setOf("type", "subId", "itemId"), resyncFrames.single().keys().asSequence().toSet())
        assertEquals("sub-1", resyncFrames.single().getString("subId"))
        assertEquals("item-1", resyncFrames.single().getString("itemId"))

        // 12. edit_queued
        val editJson = JSONObject(rpcsByMethod.getValue("edit_queued").single().paramsJson)
        assertEquals(setOf("threadId", "inputId", "text", "expectedQueueRevision"), editJson.keys().asSequence().toSet())
        assertEquals("updated prompt", editJson.getString("text"))

        // 13. resume_queue
        val resumeJson = JSONObject(rpcsByMethod.getValue("resume_queue").single().paramsJson)
        assertEquals(setOf("threadId", "expectedQueueRevision"), resumeJson.keys().asSequence().toSet())
        assertEquals(9L, resumeJson.getLong("expectedQueueRevision"))

        // 14. stop_agents
        val stopAgentsJson = JSONObject(rpcsByMethod.getValue("stop_agents").single().paramsJson)
        assertEquals(setOf("threadId", "targets"), stopAgentsJson.keys().asSequence().toSet())
        val targetsArr: JSONArray = stopAgentsJson.getJSONArray("targets")
        assertEquals(2, targetsArr.length())
        assertEquals("thread", targetsArr.getJSONObject(0).getString("kind"))
        assertEquals("native", targetsArr.getJSONObject(1).getString("kind"))
        assertEquals("claudeAgent", targetsArr.getJSONObject(1).getString("driver"))

        // 15. get_turn_item
        val turnItemJson = JSONObject(rpcsByMethod.getValue("get_turn_item").single().paramsJson)
        assertEquals(setOf("threadId", "itemId", "runId"), turnItemJson.keys().asSequence().toSet())
        assertEquals("item-1", turnItemJson.getString("itemId"))
        assertEquals("run-2", turnItemJson.getString("runId"))

        // 16. set_machine_interest
        val interestJson = JSONObject(rpcsByMethod.getValue("set_machine_interest").single().paramsJson)
        assertEquals(setOf("machine", "level"), interestJson.keys().asSequence().toSet())
        assertEquals("remote-node", interestJson.getJSONObject("machine").getString("nodeId"))
        assertEquals("Mac", interestJson.getJSONObject("machine").getString("name"))
        assertEquals("visible", interestJson.getString("level"))
    }

    @Test
    fun par07_rejectsInvalidClosedSchemaInputsFailClosed() {
        assertNull(ThreadControlWireCodec.approveWorktreeScriptParams("thr-1", "run-1", "NOT-A-VALID-SHA256"))
        assertNull(ThreadControlWireCodec.revertCheckpointParams("thr-1", restoreFiles = true, turn = 1, undo = true))
        assertNull(ThreadControlWireCodec.revertCheckpointParams("thr-1", restoreFiles = true, turn = null, undo = false))
        assertNull(ThreadControlWireCodec.stopAgentsParams("thr-1", emptyList()))
        assertNull(
            ThreadControlWireCodec.stopAgentsParams(
                "thr-1",
                listOf(
                    StopAgentTargetSpec.Thread("child-1", "run-1"),
                    StopAgentTargetSpec.Thread("child-1", "run-2"),
                ),
            ),
        )
        assertNull(ThreadControlWireCodec.persistenceControlParams("thr-1", PersistenceControlAction.PAUSE, ""))
        assertNull(ThreadControlWireCodec.setMachineInterestParams("", "Mac", MachineInterestLevel.FOCUS))
    }

    @Test
    fun par07_threadHeaderAndMenuSurfaceWorktreeGoalAndQueueControlsWhenSupported() {
        val chrome = ThreadChromeSnapshot(
            threadId = "thr-1",
            environmentId = "env-1",
            localWorkspaceAvailable = true,
            mergeTarget = "origin-1",
        )
        val destinations = ThreadChromeDestinations(
            mergeBack = {},
            restoreWorkspace = {},
            pauseGoal = {},
            resumeQueue = {},
            revertCheckpoint = {},
        )
        val headerIds = threadHeaderActions(chrome, destinations).map { it.id }
        assertTrue("merge-back" in headerIds)
        val menuIds = threadActionsMenuItems(chrome, destinations).map { it.id }
        assertTrue("restore-workspace" in menuIds)
        assertTrue("goal-pause" in menuIds)
        assertTrue("resume-queue" in menuIds)
        assertFalse("The host refuses revert_checkpoint from a phone", "revert-checkpoint" in menuIds)
    }

    // ---- PAR-14: Notification Direct Reply & Quick-Approve RemoteInput + Badge Sync ----

    @Test
    fun par14_actionBuilderCreatesMutableRemoteInputAndImmutableApproveDenyActions() {
        fun actionsFor(kind: NotificationRequestKind) = NotificationQuickActionBuilder.buildActions(
            context = context,
            environmentId = "env-1",
            threadId = "thr-9",
            requestId = "req-7",
            alertKind = "needs_you",
            notificationTag = "env-1/ev-1",
            notificationId = 0,
            requestKind = kind,
        )
        val replyAction = actionsFor(NotificationRequestKind.QUESTION).single()
        val (approveAction, denyAction) = actionsFor(NotificationRequestKind.APPROVAL).also { assertEquals(2, it.size) }

        assertEquals(1, replyAction.remoteInputs?.size)
        assertEquals(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, replyAction.remoteInputs!![0].resultKey)
        assertTrue(shadowOf(replyAction.actionIntent).flags and PendingIntent.FLAG_MUTABLE != 0)
        assertTrue(shadowOf(approveAction.actionIntent).flags and PendingIntent.FLAG_IMMUTABLE != 0)
        assertTrue(shadowOf(denyAction.actionIntent).flags and PendingIntent.FLAG_IMMUTABLE != 0)
        assertNotEquals(shadowOf(approveAction.actionIntent).requestCode, shadowOf(denyAction.actionIntent).requestCode)
        assertEquals(context.packageName, shadowOf(approveAction.actionIntent).savedIntent.`package`)
    }

    @Test
    fun par14_receiverDispatchesApproveDenyAndDirectReplyWithoutLaunchingUiAndSyncsBadge() = runBlocking {
        val (bridge, client) = connectedClient()
        NotificationReplyActionReceiver.clientOverrideForTests = { client }
        NotificationReplyActionReceiver.runSynchronouslyForTests = true

        val manager = context.getSystemService(NotificationManager::class.java)!!
        // Fail-closed on API 34 when POST_NOTIFICATIONS is not granted.
        assertFalse(
            NotificationQuickActionBuilder.postActionableAlert(
                context = context,
                environmentId = "env-1",
                threadId = "thr-9",
                requestId = "req-approve-1",
                eventId = "ev-approve-denied",
                alertKind = "needs_you",
                title = "Needs approval",
                body = "Secret deployment command",
                privacy = NotificationPrivacyMode.FULL,
                badgeCount = 3,
            ),
        )
        assertTrue(manager.activeNotifications.isEmpty())

        shadowOf(context as Application).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        assertTrue(
            NotificationQuickActionBuilder.postActionableAlert(
                context = context,
                environmentId = "env-1",
                threadId = "thr-9",
                requestId = "req-approve-1",
                eventId = "ev-approve-1",
                alertKind = "needs_you",
                title = "Needs approval",
                body = "Run deployment script?",
                privacy = NotificationPrivacyMode.FULL,
                badgeCount = 3,
            ),
        )
        assertEquals(1, manager.activeNotifications.size)
        val postedNotification = manager.activeNotifications.single().notification
        assertEquals(Notification.VISIBILITY_PRIVATE, postedNotification.visibility)
        assertFalse(postedNotification.publicVersion.extras.toString().contains("Run deployment script?"))
        assertTrue(postedNotification.publicVersion.actions.isNullOrEmpty())
        val postedTag = manager.activeNotifications.single().tag

        val receiver = NotificationReplyActionReceiver()

        // 1. Quick Approve -> resolve_request outcome=accept, cancels notification, decrements badge.
        val approveIntent = Intent(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-approve-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "approval")
            putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_TAG, postedTag)
            putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_ID, 0)
        }
        receiver.onReceive(context, approveIntent)

        val approveRpc = bridge.sentRpcs.last { it.method == "resolve_request" }
        val approveParams = JSONObject(approveRpc.paramsJson)
        assertEquals("thr-9", approveParams.getString("threadId"))
        assertEquals("req-approve-1", approveParams.getString("requestId"))
        assertEquals("accept", approveParams.getString("outcome"))
        assertTrue("Notification should be cancelled after quick approve", manager.activeNotifications.isEmpty())

        // 2. Quick Deny -> resolve_request outcome=decline
        val denyIntent = Intent(NotificationReplyActionReceiver.ACTION_QUICK_DENY).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-deny-2")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "approval")
        }
        receiver.onReceive(context, denyIntent)
        val denyParams = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
        assertEquals("req-deny-2", denyParams.getString("requestId"))
        assertEquals("decline", denyParams.getString("outcome"))

        // 3. Direct Reply to thread ask -> resolve_request outcome=answered
        val replyAskIntent = Intent(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-ask-3")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "question")
        }
        val remoteInput = RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            replyAskIntent,
            Bundle().apply { putCharSequence(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, "Use option B") },
        )
        receiver.onReceive(context, replyAskIntent)
        val answerParams = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
        assertEquals("req-ask-3", answerParams.getString("requestId"))
        assertEquals("answered", answerParams.getString("outcome"))
        assertEquals("Use option B", answerParams.getString("text"))

        // 4. Direct Reply to plain thread (no requestId) -> send_input via sendMessage
        val replyThreadIntent = Intent(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "bot_reply")
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
        }
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            replyThreadIntent,
            Bundle().apply { putCharSequence(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, "Looks good, ship it") },
        )
        receiver.onReceive(context, replyThreadIntent)
        assertTrue(bridge.sentRpcs.any { it.method == "send_input" && it.paramsJson.contains("Looks good, ship it") })

        // 5. Badge count sync clamps and clears cleanly.
        assertEquals(5, NotificationBadgeSynchronizer.sync(context, 5))
        assertEquals(5, NotificationBadgeSynchronizer.currentCount(context))
        assertEquals(999, NotificationBadgeSynchronizer.sync(context, 4200))
        assertEquals(0, NotificationBadgeSynchronizer.sync(context, -2))
        assertEquals(0, NotificationBadgeSynchronizer.currentCount(context))
    }

    @Test
    fun par14_receiverRejectsMalformedIdsAndBlankRepliesWithoutDispatching() {
        val (bridge, client) = connectedClient()
        NotificationReplyActionReceiver.clientOverrideForTests = { client }
        NotificationReplyActionReceiver.runSynchronouslyForTests = true
        val receiver = NotificationReplyActionReceiver()

        // Blank reply
        val blankReply = Intent(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
        }
        val remoteInput = RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            blankReply,
            Bundle().apply { putCharSequence(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, "   \u0000  ") },
        )
        receiver.onReceive(context, blankReply)

        // Control-char threadId on approve
        val badApprove = Intent(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr\n9")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-1")
        }
        receiver.onReceive(context, badApprove)

        // Missing requestId on deny
        val missingReq = Intent(NotificationReplyActionReceiver.ACTION_QUICK_DENY).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
        }
        receiver.onReceive(context, missingReq)

        assertTrue(bridge.sentRpcs.none { it.method == "resolve_request" || it.method == "send_input" })
    }

    // ---- C-Gate Regression Tests (P1-1..P1-5) ----

    @Test
    fun cgate_p1_1_sanitizedNewTaskIntentPreservesConcreteMimeAndReadsSpannableTextAndBlocksApkFallback() {
        val singleImage = Intent(Intent.ACTION_SEND).apply {
            type = "image/*"
            putExtra(Intent.EXTRA_TEXT, SpannableString("Screenshot from Chrome"))
            putExtra(Intent.EXTRA_STREAM, Uri.parse("content://com.example.photos/shot.png"))
        }
        val validatedSingle = ShareIntentIntake.validateIntent(
            context = context,
            intent = singleImage,
            mimeResolver = { "image/png" },
            metadataResolver = { "shot.png" to 2048L },
        )
        assertNotNull(validatedSingle)
        assertEquals("Screenshot from Chrome", validatedSingle!!.text)
        val sanitizedSingle = ShareIntentIntake.buildSanitizedNewTaskIntent(validatedSingle)
        assertEquals("image/png", sanitizedSingle.type)

        val mixedImages = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "*/*"
            putParcelableArrayListExtra(
                Intent.EXTRA_STREAM,
                arrayListOf(
                    Uri.parse("content://com.example.photos/a.png"),
                    Uri.parse("content://com.example.photos/b.jpg"),
                    Uri.parse("content://com.example.files/dropper.apk"),
                    Uri.parse("content://com.example.files/nul%00path.txt"),
                ),
            )
        }
        val validatedMixed = ShareIntentIntake.validateIntent(
            context = context,
            intent = mixedImages,
            mimeResolver = { uri ->
                when (uri.lastPathSegment) {
                    "a.png" -> "image/png"
                    "b.jpg" -> "image/jpeg"
                    else -> null
                }
            },
            metadataResolver = { uri -> (uri.lastPathSegment ?: "file") to 1024L },
        )
        assertNotNull(validatedMixed)
        assertEquals(2, validatedMixed!!.attachments.size)
        val sanitizedMixed = ShareIntentIntake.buildSanitizedNewTaskIntent(validatedMixed)
        assertEquals("*/*", sanitizedMixed.type)
    }

    @Test
    fun cgate_p1_2_and_p1_3_cutoverGatedClientFailsClosedThenRoutesAndHubRoutesSetMachineInterest() = runBlocking {
        val (bridge, live) = connectedClient()
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutoverState,
            underlyingProvider = { live },
            scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined),
            ioDispatcher = Dispatchers.Unconfined,
        )
        val ops = resolveThreadControlOperationsClient(gated)
        assertNotNull(ops)
        requireNotNull(ops)

        // While cutover is gated, PAR-07 RPC fails closed.
        val gatedRes = ops.goalControl("env-1::thr-1", GoalControlAction.PAUSE)
        assertTrue(gatedRes is CoreActionResult.Unavailable)

        // Once cutover completes, PAR-07 RPC succeeds through CutoverGatedGoatCoreClient.
        cutoverState.value = CutoverMigrationState.NoLegacyData
        val unlockedRes = ops.goalControl("env-1::thr-1", GoalControlAction.RESUME)
        assertEquals(CoreActionResult.Accepted, unlockedRes)
        assertTrue(bridge.sentRpcs.any { it.method == "goal_control" && it.paramsJson.contains("\"resume\"") })

        // P1-3: set_machine_interest routes via relaying hub env-1, NOT targeting remote-peer socket.
        val interestRes = ops.setMachineInterest(
            environmentId = "env-1",
            machineNodeId = "remote-peer-1",
            machineName = "Studio",
            level = MachineInterestLevel.FOCUS,
        )
        assertEquals(CoreActionResult.Accepted, interestRes)
        val sentInterest = bridge.sentRpcs.last { it.method == "set_machine_interest" }
        assertEquals("env-1", sentInterest.environmentId)
        assertEquals("remote-peer-1", JSONObject(sentInterest.paramsJson).getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun cgate_p1_4_localOfflineOutboxIdsExcludedFromServerQueueActions() {
        assertFalse(ThreadControlCoordinator.isServerQueuedInputId("outbox-1234"))
        assertFalse(ThreadControlCoordinator.isServerQueuedInputId("approval-5678"))
        assertFalse(ThreadControlCoordinator.isServerQueuedInputId("   "))
        assertTrue(ThreadControlCoordinator.isServerQueuedInputId("in-server-99"))
    }

    @Test
    fun cgate_p1_5_receiverClearsSpinnerOnRejectionSyncsZeroBadgeAndDoesNotMutateBadgeOnBotReply() {
        shadowOf(context as Application).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { sent ->
                when (sent.method) {
                    "resolve_request" -> false to """{"error":"rejected"}"""
                    else -> true to """{"ok":true}"""
                }
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = Dispatchers.Unconfined,
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        NotificationReplyActionReceiver.clientOverrideForTests = { client }
        NotificationReplyActionReceiver.runSynchronouslyForTests = true

        val manager = context.getSystemService(NotificationManager::class.java)!!
        assertTrue(
            NotificationQuickActionBuilder.postActionableAlert(
                context = context,
                environmentId = "env-1",
                threadId = "thr-9",
                requestId = "req-fail-1",
                eventId = "ev-fail-1",
                alertKind = "needs_you",
                title = "Approval",
                body = "Private command",
                privacy = NotificationPrivacyMode.FULL,
                badgeCount = 3,
            ),
        )
        val postedTag = manager.activeNotifications.single().tag

        val receiver = NotificationReplyActionReceiver()
        // 1. Rejection clears SystemUI spinner by reposting a safe generic recovery notification without actions.
        val failApprove = Intent(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-fail-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "approval")
            putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "needs_you")
            putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_TAG, postedTag)
            putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_ID, 0)
        }
        receiver.onReceive(context, failApprove)
        val recovered = manager.activeNotifications.single { it.tag == postedTag }.notification
        assertEquals(Notification.VISIBILITY_PRIVATE, recovered.visibility)
        assertTrue(recovered.actions.isNullOrEmpty())
        assertTrue(recovered.extras.getString(Notification.EXTRA_TEXT).orEmpty().contains("Could not send response"))

        // 2. Replying to a bot_reply notification must NOT decrement needsYouCount badge.
        NotificationBadgeSynchronizer.sync(context, 4)
        val botReplyIntent = Intent(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-bot")
            putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "bot_reply")
        }
        val remoteInput = RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            botReplyIntent,
            Bundle().apply { putCharSequence(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, "Thanks bot") },
        )
        receiver.onReceive(context, botReplyIntent)
        assertEquals(4, NotificationBadgeSynchronizer.currentCount(context))

        // 3. Accepting last needs_you when live needsYouCount == 0 syncs badge to 0 (not 3).
        bridge.rpcResponder = { true to """{"ok":true}""" }
        val okApprove = Intent(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE).apply {
            `package` = context.packageName
            putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-9")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-last-1")
            putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "approval")
            putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "needs_you")
            putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_TAG, postedTag)
            putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_ID, 0)
        }
        receiver.onReceive(context, okApprove)
        assertEquals(0, NotificationBadgeSynchronizer.currentCount(context))
    }
}
