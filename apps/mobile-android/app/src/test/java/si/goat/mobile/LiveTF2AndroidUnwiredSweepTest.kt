package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.git.GitRefKind
import si.goat.mobile.features.git.GitStackedAction
import si.goat.mobile.features.git.GitStackedActionRequest
import si.goat.mobile.core.rpc.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.notes.NoteModelSelection
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteStartWorkRequest
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteWorkTarget
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.auth.ProjectMetadataUpdate
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewCommentDraft
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerKind
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserMouseButton
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspaceStrategy
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.machines.WorktreeCleanupPatch
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import java.io.File
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.app.CutoverMigrationState

/**
 * Red-first contract suite for the Android TF2-B Full Unwired-Surface Sweep:
 * 1. 100% [GoatRouteName] registration and reachability via [registerWorkspaceDestinations].
 * 2. Live Wave 11F services for [LiveGoatCoreClient] and [CutoverGatedGoatCoreClient] (while
 *    [UnboundGoatCoreClient] stays [Wave11FServices.None]).
 * 3. Live RPC wiring across Settings, GoatBot, Git, Notes, Media, Pull Requests, Rich Content /
 *    Artifacts, Cloud/Projects, NewTask, ComposerAttach, Palette, Usage, Thread history/fork,
 *    InboxQueueClient, and ThreadsListActionsClient (zero HOST_CALL_NOT_ATTACHED / Unconfigured*).
 * 4. 100% [CutoverGatedGoatCoreClient] fail-closed gating and post-cutover forwarding parity.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF2AndroidUnwiredSweepTest {

    private fun attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-hub-1",
    ): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            ioDispatcher = dispatcher,
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = "pen-$envId-1",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            "pen-$envId-1",
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", "Mac Studio")
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            "pen-$envId-1",
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "proj-goat")
                            .put("title", "goat")
                            .put("workspaceRoot", "/Users/jun/Developer/goat"),
                    ),
                )
                .toString(),
        )
        return client
    }

    @Test
    fun everyGoatRouteNameIsRegisteredAndReachableOnLiveHost() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        val services = wave11fServicesFor(live)
        assertNotNull("LiveGoatCoreClient must expose remoteBrowserSource", services.remoteBrowserSource)
        assertNotNull("LiveGoatCoreClient must expose devicePreviewSource", services.devicePreviewSource)
        assertNotNull("LiveGoatCoreClient must expose thread Wave11F services", services.thread)
        assertNotNull("LiveGoatCoreClient must expose historySearch", services.thread?.historySearch)
        assertSame(Wave11FServices.None, wave11fServicesFor(UnboundGoatCoreClient()))

        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = live,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = false,
                remoteBrowserSource = services.remoteBrowserSource,
                devicePreviewSource = services.devicePreviewSource,
                lastOpenedThreadId = { null },
            )
        }
        val missing = GoatRouteName.entries.filterNot { registry.isRegistered(it) }
        assertEquals("Every GoatRouteName entry must be registered", emptyList<GoatRouteName>(), missing)

        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val ref = GoatThreadRef("env-hub-1", "thr-1")
        val criticalRoutes = listOf(
            GoatRoute.ThreadReview(ref),
            GoatRoute.ThreadReviewComment(ref),
            GoatRoute.ThreadTerminal(ref),
            GoatRoute.ThreadFiles(GoatFilesScope("env-hub-1", threadId = "thr-1")),
            GoatRoute.ThreadFile(GoatFilesScope("env-hub-1", threadId = "thr-1"), listOf("README.md"), line = 1),
            GoatRoute.ProjectFiles("env-hub-1", "proj-goat"),
            GoatRoute.ThreadAgents(ref),
            GoatRoute.ThreadBrowserPreview(ref),
            GoatRoute.ThreadDevicePreview(ref),
            GoatRoute.Decisions,
            GoatRoute.MediaStudio("env-hub-1"),
            GoatRoute.PullRequests,
            GoatRoute.GitOverview(ref),
            GoatRoute.GitCommit(ref),
            GoatRoute.GitBranches(ref),
            GoatRoute.GitConfirm(ref),
            requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsHubNodes)),
            requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsKeyboard)),
            requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTasks)),
            requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview)),
        )
        for (route in criticalRoutes) {
            assertTrue("Navigator must draw ${route.name}", navigator.canDraw(route))
        }
    }

    @Test
    fun liveClientWiresSettingsAndGoatBotServicesOverCanonicalRpc() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_scheduled_tasks" -> true to JSONObject().put(
                    "tasks",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "task-1")
                            .put("title", "Nightly sweep")
                            .put("prompt", "Check CI")
                            .put("projectId", "proj-goat")
                            .put("enabled", true),
                    ),
                ).toString()
                "create_scheduled_task", "update_scheduled_task" -> true to JSONObject()
                    .put("id", "task-1")
                    .put("title", "Nightly sweep")
                    .put("prompt", "Check CI")
                    .put("projectId", "proj-goat")
                    .put("enabled", true)
                    .toString()
                "list_bots" -> true to JSONObject().put("bots", JSONArray()).toString()
                "list_bot_proposals" -> true to JSONObject().put("proposals", JSONArray()).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        assertFalse(
            "LiveGoatCoreClient.settingsSuite must not be UnconfiguredSettingsSuiteService",
            live.settingsSuite is UnconfiguredSettingsSuiteService,
        )
        assertFalse(
            "LiveGoatCoreClient.goatBotFull must not be UnconfiguredGoatBotFullService",
            live.goatBotFull("bot-1", "env-hub-1") is UnconfiguredGoatBotFullService,
        )

        val snap = live.settingsSuite.loadSnapshot()
        assertTrue("settingsSuite.loadSnapshot must succeed: $snap", snap is M4CResult.Success)

        val localToggleRes = live.settingsSuite.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        assertTrue("device-local settingsSuite.apply must succeed: $localToggleRes", localToggleRes is M4CResult.Success)
        assertFalse(
            "device-local toggle must not emit invalid client_settings_update",
            bridge.sentRpcs.any { it.method == "client_settings_update" },
        )

        val toggleRes = live.settingsSuite.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_BOT_ALERTS, true))
        assertTrue("host-backed settingsSuite.apply must succeed: $toggleRes", toggleRes is M4CResult.Success)
        assertTrue(bridge.sentRpcs.any { it.method == "update_settings" })

        val upsertRes = live.settingsSuite.upsertScheduledTask(
            "env-hub-1",
            ScheduledTaskUpsertRequest(
                title = "Nightly sweep",
                prompt = "Check CI",
                projectId = "proj-goat",
                modelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
                schedule = ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2, 3, 4, 5)),
                enabled = true,
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
            ),
        )
        assertTrue("upsertScheduledTask must succeed: $upsertRes", upsertRes is M4CResult.Success)
        assertTrue(bridge.sentRpcs.any { it.method == "create_scheduled_task" })

        val bot = live.goatBotFull("bot-1", "env-hub-1")
        assertTrue("goatBotFull.loadSnapshot must succeed", bot.loadSnapshot() is M4CResult.Success)
        assertTrue("goatBotFull.openNewChat must succeed", bot.openNewChat() is M4CResult.Success)
        assertTrue(bridge.sentRpcs.any { it.method == "bot_chat_tab" })
    }

    @Test
    fun liveClientWiresGitNotesPullRequestsArtifactsCloudAttachPaletteUsageAndActions() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "git_status" -> true to JSONObject()
                    .put("isRepo", true)
                    .put("branch", "goat2")
                    .put("hasUpstream", true)
                    .toString()
                "list_refs" -> true to JSONObject()
                    .put("refs", JSONArray().put(JSONObject().put("name", "goat2").put("current", true)))
                    .toString()
                "git_run_action" -> true to JSONObject().put("toastTitle", "Committed").toString()
                "git_pull" -> true to JSONObject().put("status", "pulled").put("branch", "goat2").toString()
                "git_checkout_branch", "git_create_branch" -> true to JSONObject().put("branch", "feat/sweep").toString()
                "artifact_list" -> true to JSONObject().put("artifacts", JSONArray()).put("complete", true).toString()
                "pull_request_list" -> true to JSONObject().put("entries", JSONArray()).toString()
                "search_threads" -> true to JSONObject().put(
                    "hits",
                    JSONArray().put(
                        JSONObject()
                            .put("threadId", "thr-1")
                            .put("title", "Sweep")
                            .put("source", "assistant")
                            .put("snippet", "matched"),
                    ),
                ).toString()
                "fork_thread" -> true to JSONObject().put("threadId", "thr-fork-1").toString()
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_delete_receipts" -> true to JSONObject().put("receipts", JSONArray()).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        // GitHostCalls
        val gitStatus = live.loadGitStatus("env-hub-1", "thr-1")
        assertTrue("loadGitStatus must be live: $gitStatus", gitStatus is CoreValueResult.Success)
        assertTrue(live.listGitBranches("env-hub-1", "thr-1", refKind = GitRefKind.LOCAL) is CoreValueResult.Success)
        assertTrue(
            live.runGitStackedAction("env-hub-1", "thr-1", GitStackedActionRequest(GitStackedAction.COMMIT, "msg"))
                is CoreValueResult.Success,
        )
        assertTrue(live.pullGitBranch("env-hub-1", "thr-1") is CoreValueResult.Success)
        assertTrue(live.switchGitBranch("env-hub-1", "thr-1", "feat/sweep") is CoreValueResult.Success)
        assertTrue(live.createGitBranch("env-hub-1", "thr-1", "feat/sweep") is CoreValueResult.Success)

        // NotesHostCalls (outbox + RPC)
        val outboxRow = NoteOutboxRow("env-hub-1", "a.md", "hi", NoteStatus.IDEA, null, 1L)
        assertTrue(live.saveNoteOutboxRow(outboxRow) is CoreValueResult.Success)
        val loadedOutbox = live.loadNoteOutbox()
        assertTrue(loadedOutbox is CoreValueResult.Success && loadedOutbox.value.size == 1)
        assertTrue(live.removeNoteOutboxRow("env-hub-1", "a.md") is CoreValueResult.Success)
        assertNotEqualsNotAttached(live.writeNote("env-hub-1", NoteWriteRequest("a.md", "body")))

        // MediaHostCalls (never HOST_CALL_NOT_ATTACHED)
        assertNotEqualsNotAttached(live.fetchMediaLibrary("env-hub-1", MediaLibraryQuery()))
        assertNotEqualsNotAttached(live.updateMediaItem("env-hub-1", "m1", MediaLibraryUpdateArgs(true)))

        // PullRequestCoreCalls
        assertTrue(live.loadPullRequestEnvironments() is CoreValueResult.Success)
        assertTrue(
            live.listPullRequests("env-hub-1", PullRequestListInput(PullRequestListState.OPEN))
                is CoreValueResult.Success,
        )
        val prRef = PullRequestRef("env-hub-1", "proj-goat", "goat-si/goat", 42)
        assertTrue(
            live.runPullRequestAction(PullRequestActionInput(prRef, PullRequestAction.APPROVE_WORKFLOWS))
                is CoreValueResult.Success,
        )

        // GoatRichContentHost
        val artifacts = live.listArtifacts("env-hub-1")
        assertTrue("listArtifacts must succeed: $artifacts", artifacts is HostCallResult.Success)

        // Wave12GCloudCoreCalls + ComposerAttachHostCalls + Palette + Usage + History/Fork
        assertTrue(live.loadManagedProjects() is CoreValueResult.Success)
        assertEquals(
            CoreActionResult.Accepted,
            live.updateManagedProject("env-hub-1", "proj-goat", ProjectMetadataUpdate(pinned = true)),
        )
        assertTrue(live.getComposerFileAttachmentCapability("env-hub-1") is CoreValueResult.Success)
        assertTrue(live.getQuestionAttachmentsCapability("env-hub-1") is CoreValueResult.Success)
        assertTrue(live.getThreadPersistenceState("env-hub-1::thr-1") is CoreValueResult.Success)
        assertTrue(live.loadPaletteProjects() is CoreValueResult.Success)
        assertTrue(live.searchThreadMessages(listOf("env-hub-1"), "sweep") is CoreValueResult.Success)
        assertTrue(live.hostMemoryAvailable("env-hub-1") is CoreValueResult.Success)
        assertTrue(live.loadScopedUsageLedger(UsageScopedTarget.Fleet) is CoreValueResult.Success)
        assertTrue(live.loadFleetUsageSnapshot() is CoreValueResult.Success)
        val (forkRes, forkedId) = live.forkThreadFromMessage("env-hub-1::thr-1", "msg-1")
        assertEquals(CoreActionResult.Accepted, forkRes)
        assertTrue(forkedId?.contains("thr-fork-1") == true)
        assertEquals(CoreActionResult.Accepted, live.loadOlderThreadHistory("env-hub-1::thr-1"))

        // InboxQueueClient + ThreadsListActionsClient (incl. CustomSnooze)
        val liveAsCore: si.goat.mobile.core.models.GoatCoreClient = live
        assertTrue("LiveGoatCoreClient must implement InboxQueueClient", liveAsCore is InboxQueueClient)
        val inboxClient = liveAsCore as InboxQueueClient
        val inboxRef = InboxRequestRef("item-1", "env-hub-1", "env-hub-1", "thr-1", "req-1")
        assertEquals(CoreActionResult.Accepted, inboxClient.answerInboxDecision(inboxRef, "opt-1"))
        assertEquals(CoreActionResult.Accepted, inboxClient.respondInboxHandoff(inboxRef, InboxHandoffAction.COMPLETED))
        assertEquals(CoreActionResult.Accepted, inboxClient.openInboxSecret(inboxRef))
        assertEquals(CoreActionResult.Accepted, inboxClient.answerInboxSecret(inboxRef, InboxSecretReply.Decline()))

        assertTrue("LiveGoatCoreClient must implement ThreadsListActionsClient", liveAsCore is ThreadsListActionsClient)
        val threadActions = liveAsCore as ThreadsListActionsClient
        assertEquals(CoreActionResult.Accepted, threadActions.snoozeThread("env-hub-1::thr-1", 1_800_000_000_000L, "Tomorrow"))
        assertEquals(CoreActionResult.Accepted, threadActions.unsnoozeThread("env-hub-1::thr-1"))
        assertEquals(CoreActionResult.Accepted, threadActions.renameThread("env-hub-1::thr-1", "Renamed"))
        assertEquals(CoreActionResult.Accepted, threadActions.settleThread("env-hub-1::thr-1"))
        assertEquals(CoreActionResult.Accepted, threadActions.deleteThread("env-hub-1::thr-1"))
    }

    @Test
    fun cutoverGatedClientForwardsAllSuperinterfacesAndFailsClosedWhilePending() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        var created = 0
        val preview = PreviewGoatCoreClient()
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverState,
            underlyingProvider = {
                created += 1
                preview
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        // While gated: fails closed and never invokes underlyingProvider
        assertEquals(0, created)
        assertTrue(gated.loadGitStatus("host-mac-lan", "t1") is CoreValueResult.Failure)
        assertTrue(gated.loadNotesFeed("host-mac-lan") is CoreValueResult.Failure)
        assertTrue(gated.fetchMediaLibrary("host-mac-lan") is CoreValueResult.Failure)
        assertTrue(gated.loadPullRequestEnvironments() is CoreValueResult.Failure)
        assertTrue(gated.listArtifacts("host-mac-lan") is HostCallResult.Failure)
        assertTrue(gated.loadManagedProjects() is CoreValueResult.Failure)
        assertTrue(gated.getComposerFileAttachmentCapability("host-mac-lan") is CoreValueResult.Failure)
        assertTrue(gated.loadPaletteProjects() is CoreValueResult.Failure)
        assertTrue(gated.loadScopedUsageLedger(UsageScopedTarget.Fleet) is CoreValueResult.Failure)
        assertTrue(gated.settingsSuite.loadSnapshot() is M4CResult.Failure)
        assertTrue(gated.goatBotFull(null, null).loadSnapshot() is M4CResult.Failure)
        assertEquals(0, created)

        // After cutover settles: forwards 100% to underlying client
        cutoverState.value = CutoverMigrationState.NoLegacyData
        runCurrent()
        assertEquals(1, created)

        assertTrue(gated.loadGitStatus("host-mac-lan", "t1") is CoreValueResult.Success)
        assertTrue(gated.loadNotesFeed("host-mac-lan") is CoreValueResult.Success)
        assertTrue(gated.fetchMediaLibrary("host-mac-lan") is CoreValueResult.Success)
        assertTrue(gated.loadPullRequestEnvironments() is CoreValueResult.Success)
        assertTrue(gated.listArtifacts("host-mac-lan") is HostCallResult.Success)
        assertTrue(gated.loadManagedProjects() is CoreValueResult.Success)
        assertTrue(gated.getComposerFileAttachmentCapability("host-mac-lan") is CoreValueResult.Success)
        assertTrue(gated.loadPaletteProjects() is CoreValueResult.Success)
        assertTrue(gated.loadScopedUsageLedger(UsageScopedTarget.Fleet) is CoreValueResult.Success)
        assertTrue(gated.loadFleetUsageSnapshot() is CoreValueResult.Success)
        assertTrue(gated.settingsSuite.loadSnapshot() is M4CResult.Success)
        assertTrue(gated.goatBotFull(null, null).loadSnapshot() is M4CResult.Success)
        assertTrue(gated.loadNewTaskModels("env-studio", "proj-goat") is CoreValueResult.Success ||
            gated.loadNewTaskModels("host-mac-lan", "proj-goat") is CoreValueResult.Success ||
            gated.supportsNewTaskCatalog)
        val gatedAsCore: si.goat.mobile.core.models.GoatCoreClient = gated
        assertTrue("CutoverGatedGoatCoreClient must implement InboxQueueClient", gatedAsCore is InboxQueueClient)
        assertTrue("CutoverGatedGoatCoreClient must implement ThreadsListActionsClient", gatedAsCore is ThreadsListActionsClient)
        assertNotNull("wave11fServicesFor(gated) must expose live/preview services", wave11fServicesFor(gated).remoteBrowserSource)
        assertNotNull("wave11fServicesFor(gated) must expose devicePreviewSource", wave11fServicesFor(gated).devicePreviewSource)
        assertNotNull("wave11fServicesFor(gated) must expose thread historySearch", wave11fServicesFor(gated).thread?.historySearch)
        assertEquals(ComposerSelection(), ComposerSelection())
    }

    @Test
    fun livePenHttpGetUsesTempSinkPathAndDeletesFile() = runTest {
        val pairedHost = PersistedPairedHost(
            environmentId = "env-hub-1",
            label = "Mac Studio",
            nodeId = "node-mac-1",
            remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            deviceId = "dev-phone-1",
            relays = listOf("wss://relay.example"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        var capturedRequest: JSONObject? = null
        var sinkFileDuringCall: File? = null
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { id -> if (id == "env-hub-1") pairedHost else null },
            identityFor = {
                PenPhoneIdentityRecord(
                    nodeId = "phone-node-1",
                    noisePubB64 = "p",
                    signPubB64 = "s",
                    noiseKeyB64 = "k",
                )
            },
            socketFor = { "pen-env-hub-1-1" },
            execute = { req, body ->
                capturedRequest = req
                assertEquals(null, body)
                val sinkPath = req.optString("sinkPath")
                assertTrue("GET must supply non-blank sinkPath for fetch_to_sink", sinkPath.isNotBlank())
                val file = File(sinkPath)
                sinkFileDuringCall = file
                val payload = """{"items":[{"id":"m1"}]}"""
                file.writeText(payload, Charsets.UTF_8)
                JSONObject()
                    .put("status", 200)
                    .put("contentType", "application/json")
                    .put("bytesWritten", payload.toByteArray(Charsets.UTF_8).size)
            },
        )

        val (status, body) = penHttp.get("env-hub-1", "/api/media-gen/library?limit=20")
        assertEquals(200, status)
        assertEquals("""{"items":[{"id":"m1"}]}""", body)
        assertEquals("GET", capturedRequest?.optString("method"))
        assertEquals(LivePenHttp.MAX_JSON_BYTES, capturedRequest?.optLong("maxBytes"))
        assertFalse("Temp sink file must be deleted after GET", sinkFileDuringCall?.exists() == true)
    }

    @Test
    fun wireContractsMatchClientFrameSchemaForAllFixedRpcs() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "start_thread", "fork_thread" -> true to JSONObject().put("threadId", "thr-new-1").toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        fun lastRpcParams(method: String): JSONObject {
            val rec = bridge.sentRpcs.lastOrNull { it.method == method }
            assertNotNull("Expected RPC '$method' to have been sent", rec)
            return JSONObject(rec!!.paramsJson)
        }

        // 1. start_thread: root strategy (no startFromOrigin) + modelSelection.instanceId
        live.startNewTask(
            NewTaskStartRequest(
                requestId = "req-root-1",
                environmentId = "env-hub-1",
                projectId = "proj-goat",
                workspaceRoot = "/Users/jun/Developer/goat",
                workspaceMode = NewTaskWorkspaceMode.LOCAL,
                branch = null,
                worktreePath = null,
                startFromOrigin = true,
                selection = ComposerSelection(modelId = "gpt-5", providerInstanceId = "codex"),
                text = "Run audit",
                attachments = emptyList(),
            ),
        )
        val rootStart = lastRpcParams("start_thread")
        val rootStrat = rootStart.getJSONObject("workspaceStrategy")
        assertEquals("root", rootStrat.getString("type"))
        assertFalse("root workspaceStrategy must omit startFromOrigin", rootStrat.has("startFromOrigin"))
        val rootModel = rootStart.getJSONObject("modelSelection")
        assertEquals("codex", rootModel.getString("instanceId"))
        assertFalse(rootModel.has("providerInstanceId"))

        // 2. start_thread (worktree) + startFleetThread (ClosedMachineRef object)
        live.startNewTask(
            NewTaskStartRequest(
                requestId = "req-wt-1",
                environmentId = "env-hub-1",
                projectId = "proj-goat",
                workspaceRoot = "/Users/jun/Developer/goat",
                workspaceMode = NewTaskWorkspaceMode.WORKTREE,
                branch = "feat/sweep",
                worktreePath = null,
                startFromOrigin = true,
                selection = ComposerSelection(modelId = "gpt-5", providerInstanceId = "codex"),
                text = "Worktree task",
                attachments = emptyList(),
            ),
        )
        val wtStrat = lastRpcParams("start_thread").getJSONObject("workspaceStrategy")
        assertEquals("worktree", wtStrat.getString("type"))
        assertTrue(wtStrat.getBoolean("startFromOrigin"))

        live.startFleetThread(
            NewTaskFleetStartRequest(
                transportEnvironmentId = "env-hub-1",
                machineEnvironmentId = "mac-mini-1",
                projectId = "proj-goat",
                workspaceRoot = "/repo",
                workspaceMode = NewTaskWorkspaceMode.LOCAL,
                branch = null,
                worktreePath = null,
                startFromOrigin = false,
                selection = ComposerSelection(),
                text = "Fleet",
                uploadedAttachments = emptyList(),
                commandId = "cmd-fleet-1",
            ),
        )
        val fleetMachine = lastRpcParams("start_thread").getJSONObject("machine")
        assertEquals("mac-mini-1", fleetMachine.getString("nodeId"))
        assertTrue(fleetMachine.getString("name").isNotBlank())

        // 3. ClosedMachineRef on openNewTaskFleetMachine, loadScopedUsageLedger, Notes, setEnvironmentEnabled
        live.openNewTaskFleetMachine("env-hub-1", "mac-mini-1")
        assertNotNull(lastRpcParams("get_machine_new_thread_options").optJSONObject("machine"))
        live.loadScopedUsageLedger(UsageScopedTarget.Machine("mac-mini-1", "Mac Mini"))
        assertNotNull(lastRpcParams("query_usage").optJSONObject("machine"))
        live.startNoteWork(
            "env-hub-1",
            NoteStartWorkRequest(
                path = "idea.md",
                target = NoteWorkTarget.Host("mac-mini-1", "/repo"),
                modelSelection = NoteModelSelection("codex", "gpt-5"),
                requestId = "req-note-1",
            ),
        )
        val noteStart = lastRpcParams("notes.startWork")
        assertEquals("host", noteStart.getJSONObject("target").getString("type"))
        assertEquals("mac-mini-1", noteStart.getJSONObject("target").getString("host"))
        assertEquals("codex", noteStart.getJSONObject("modelSelection").getString("instanceId"))
        live.settingsSuite.setEnvironmentEnabled("env-hub-1", true)
        // The switch pauses this phone's own connection (setHostEnabledForRuntime), so no machine setting changes on the host.
        assertTrue(bridge.sentRpcs.none { it.method == "set_machine_enabled" })

        // 4. PullRequest closed schemas
        val prRef = PullRequestRef("env-hub-1", "proj-goat", "goat-si/goat", 99)
        live.listPullRequests("env-hub-1", PullRequestListInput(PullRequestListState.OPEN, limit = 150))
        assertEquals(50, lastRpcParams("pull_request_list").getInt("limit"))

        live.setPullRequestFilesViewed(prRef, listOf(PullRequestFileViewedChange("a.kt", viewed = true, revision = "rev1")))
        val viewedInput = lastRpcParams("pull_request_set_file_viewed").getJSONObject("input")
        assertFalse("pull_request_set_file_viewed input must omit revision", viewedInput.has("revision"))

        live.submitPullRequestReview(
            PullRequestSubmitReviewInput(
                ref = prRef,
                verdict = PullRequestReviewVerdict.COMMENT,
                body = "Looks good",
                comments = listOf(
                    PullRequestReviewCommentDraft("a.kt", PullRequestReviewPosition.Added(12), "Nice"),
                    PullRequestReviewCommentDraft("b.kt", PullRequestReviewPosition.Deleted(4), "Old"),
                    PullRequestReviewCommentDraft("c.kt", PullRequestReviewPosition.Context(5, 6, PullRequestDiffSide.RIGHT), "Ctx"),
                ),
            ),
        )
        val reviewComments = lastRpcParams("pull_request_submit_review").getJSONObject("input").getJSONArray("comments")
        assertEquals("added", reviewComments.getJSONObject(0).getJSONObject("position").getString("kind"))
        assertEquals(12, reviewComments.getJSONObject(0).getJSONObject("position").getInt("newLine"))
        assertFalse(reviewComments.getJSONObject(0).has("line"))
        assertEquals("deleted", reviewComments.getJSONObject(1).getJSONObject("position").getString("kind"))
        assertEquals("context", reviewComments.getJSONObject(2).getJSONObject("position").getString("kind"))

        live.requestPullRequestReviewers(
            prRef,
            listOf(PullRequestReviewerCandidate("u-1", PullRequestReviewerKind.USER, "jun", isRequested = false)),
            requested = true,
        )
        val reviewerObj = lastRpcParams("pull_request_request_reviewers")
            .getJSONObject("input").getJSONArray("reviewers").getJSONObject(0)
        assertEquals("u-1", reviewerObj.getString("id"))
        assertEquals("user", reviewerObj.getString("kind"))
        assertFalse("pull_request_request_reviewers must omit login", reviewerObj.has("login"))

        // 5. SettingsSuite + GoatBotFull schemas
        live.settingsSuite.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_BOT_ALERTS, true))
        assertEquals("needs_you", lastRpcParams("update_settings").getString("goatBotAlerts"))

        live.settingsSuite.apply(SettingsMutation.SelectBotModel(model = "gpt-5", provider = "codex"))
        assertEquals("codex", lastRpcParams("update_bot").getJSONObject("defaultModelSelection").getString("instanceId"))

        // A backup model is only added to a list the computer has sent (D2-NEW-04).
        for (frame in listOf(
            """{"type":"cards_reset","subId":"s-bots"}""",
            """{"type":"bot_changed","subId":"s-bots","bot":{"botId":"goat","role":"main","name":"GOAT","sessionThreadId":"thr-bot-main","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}}""",
            """{"type":"cards_caught_up","subId":"s-bots"}""",
        )) bridge.emitInboundFrame("env-hub-1", "pen-env-hub-1-1", frame)
        runCurrent()
        live.settingsSuite.apply(SettingsMutation.AddBackupModel(id = "fb-1", model = "sonnet", provider = "claude"))
        val fb = lastRpcParams("update_bot").getJSONArray("approvedFallbacks").getJSONObject(0)
        assertEquals("claude", fb.getJSONObject("selection").getString("instanceId"))

        live.settingsSuite.resetHostAppearance()
        assertEquals("resetToDefault", lastRpcParams("update_appearance").getJSONObject("themeAction").getString("kind"))

        // Notification writes need the computer's current settings first (applyHostNotificationsPatchImpl fails closed).
        bridge.emitInboundFrame(
            "env-hub-1", "pen-env-hub-1-1", """{"type":"settings","settings":{"notifications":{"agentScope":"all_agents"}}}""",
        )
        runCurrent()
        live.settingsSuite.setAgentAlertScope(SettingsAgentAlertScope.OWNED_AGENTS_ONLY)
        assertEquals("owned_agents_only", lastRpcParams("update_settings").getJSONObject("notifications").getString("agentScope"))

        // Android refuses worktree cleanup edits and says so (LiveSettingsSuiteService.updateWorktreeCleanup); nothing is sent.
        val settingsWrites = bridge.sentRpcs.count { it.method == "update_settings" }
        val cleanup = live.settingsSuite.updateWorktreeCleanup("env-hub-1", WorktreeCleanupPatch(worktreeKeepRecent = 5, hasWorktreeKeepRecent = true))
        assertTrue(cleanup is M4CResult.Failure)
        assertEquals(settingsWrites, bridge.sentRpcs.count { it.method == "update_settings" })

        live.settingsSuite.upsertScheduledTask(
            "env-hub-1",
            ScheduledTaskUpsertRequest(
                title = "Morning",
                prompt = "Check status",
                projectId = "proj-goat",
                modelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
                schedule = ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2)),
                enabled = true,
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
            ),
        )
        assertEquals("fixed_time", lastRpcParams("create_scheduled_task").getJSONObject("schedule").getString("type"))

        // Android refuses the URL token rotation and points to the signing secret; nothing is sent.
        assertTrue(live.settingsSuite.rotateScheduledTaskWebhookToken("env-hub-1", "task-1") is M4CResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.method == "rotate_webhook_token" })

        val bot = live.goatBotFull("bot-1", "env-hub-1")
        bot.openNewChat()
        assertEquals("open", lastRpcParams("bot_chat_tab").getJSONObject("action").getString("op"))
        bot.createRoutine("Check builds")
        assertEquals("fixed_time", lastRpcParams("create_scheduled_task").getJSONObject("schedule").getString("type"))
        bot.selectModel(ComposerSelection(modelId = "gpt-5", providerInstanceId = "codex"))
        assertEquals("codex", lastRpcParams("update_bot").getJSONObject("defaultModelSelection").getString("instanceId"))
        assertTrue(bot.stopFollowingThread("env-hub-1", "thr-1") is M4CResult.Failure)

        // 6. InboxQueue + ThreadsListActions + RichContent
        val inboxRef = InboxRequestRef("i1", "env-hub-1", "env-hub-1", "thr-1", "req-1")
        (live as InboxQueueClient).respondInboxHandoff(inboxRef, InboxHandoffAction.ALLOW_SESSION)
        assertEquals("acceptForSession", lastRpcParams("resolve_request").getString("outcome"))
        (live as InboxQueueClient).answerInboxSecret(inboxRef, InboxSecretReply.Reference("1password", "op://vault/item"))
        val secretAns = lastRpcParams("answer_secret_request").getJSONObject("answer")
        assertEquals("reference", secretAns.getString("type"))
        assertEquals("1password", secretAns.getJSONObject("reference").getString("provider"))

        (live as ThreadsListActionsClient).forkThread("env-hub-1::thr-1", newWorktree = true)
        assertTrue(lastRpcParams("fork_thread").getJSONObject("worktree").getBoolean("includeUncommitted"))

        // The app page comes from the turn item's attachment (LiveTF5CBotsMcpLibraryTest covers the whole path).
        live.resolveMcpApp("env-hub-1", "thr-1", "item-1", revision = "1")
        assertEquals("item-1", lastRpcParams("get_turn_item").getString("itemId"))
        assertEquals("thr-1", lastRpcParams("create_asset_url").getString("threadId"))
        assertTrue(bridge.sentRpcs.none { it.method == "mcp_app_request" })

        // 7. Wave 11F LiveRemoteBrowserSource + LiveDevicePreviewSource
        val wave11f = wave11fServicesFor(live)
        wave11f.remoteBrowserSource!!.client.sendInput(
            "env-hub-1::thr-1",
            RemoteBrowserSurface.BROWSER,
            tabId = "tab-1",
            generation = 1L,
            input = RemoteBrowserInput.Mouse(RemoteBrowserInput.Mouse.Action.DOWN, 10, 20, RemoteBrowserMouseButton.LEFT, 1, 1),
        )
        val liveInput = lastRpcParams("live_view_input")
        assertEquals("browser", liveInput.getString("surface"))
        assertEquals("mouse", liveInput.getJSONObject("event").getString("type"))

        // Without a binary stream a tap goes through the host's phone relay.
        wave11f.devicePreviewSource!!.client.sendInput(DevicePreviewKey("host-1", "dev-1"), DeviceInput.Tap(0.5, 0.25))
        val relay = lastRpcParams("device_settings").getJSONObject("request")
        assertEquals("phoneInput", relay.getString("kind"))
        assertEquals("dev-1", relay.getString("deviceId"))
        val tap = relay.getJSONObject("input")
        assertEquals("tap", tap.getString("type"))
        assertEquals("x is twice y", tap.getDouble("x"), tap.getDouble("y") * 2, 1.0)

        val inspectFailure = runCatching {
            wave11f.devicePreviewSource!!.client.inspectDeviceTools()
        }.exceptionOrNull()
        assertTrue(
            "inspectDeviceTools uses Pen HTTP /api/device/action and fails honestly when no Pen HTTP executor is attached",
            inspectFailure is IllegalStateException,
        )
    }

    @Test
    fun p1FixesPreserveNewestFirstOrderAndRejectUnsupportedOperationsHonestly() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var pageCall = 0
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> {
                    pageCall += 1
                    val line = if (pageCall == 1) {
                        JSONObject()
                            .put("seq", 10L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "msg-new")
                                    .put("type", "assistant_message")
                                    .put("text", "Newest reply"),
                            )
                    } else {
                        JSONObject()
                            .put("seq", 2L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "msg-old")
                                    .put("type", "assistant_message")
                                    .put("text", "Older reply"),
                            )
                    }
                    true to JSONObject()
                        .put("lines", JSONArray().put(line))
                        .put("hasMore", pageCall == 1)
                        .toString()
                }
                "change_thread" -> false to JSONObject().put("message", "Denied").toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        // P1-1: loadOlderThreadHistory appends older history at the tail of newest-first items
        val threadKey = "env-hub-1::thr-order"
        live.observeThread(threadKey)
        runCurrent()
        assertEquals(CoreActionResult.Accepted, live.loadOlderThreadHistory(threadKey))
        val orderedIds = live.observeThread(threadKey).value?.items?.map { it.id }.orEmpty()
        assertEquals(
            "Newest message must remain at index 0 with older history appended at tail",
            listOf("msg-new", "msg-old"),
            orderedIds,
        )

        // P1-2a: deleteNote must use canonical notes.delete and NEVER invoke memory_remove_file
        val delNote = live.deleteNote("env-hub-1", "idea.md", "rev-1")
        assertTrue("deleteNote must succeed via canonical notes.delete: $delNote", delNote is CoreValueResult.Success)
        assertTrue("deleteNote must send canonical notes.delete RPC", bridge.sentRpcs.any { it.method == "notes.delete" })
        assertFalse(
            "deleteNote must never touch host memory_remove_file",
            bridge.sentRpcs.any { it.method == "memory_remove_file" },
        )

        // P1-2b: prepareFleetStartAttachments & bot attachments refuse non-empty honestly
        val fleetAtt = ComposerAttachment("a1", "shot.png", AttachmentKind.IMAGE, "1 KB", uriString = "content://a1")
        assertTrue(live.prepareFleetStartAttachments("env-hub-1", "r1", emptyList()) is CoreValueResult.Success)
        assertTrue(live.prepareFleetStartAttachments("env-hub-1", "r2", listOf(fleetAtt)) is CoreValueResult.Failure)

        val bot = live.goatBotFull("bot-1", "env-hub-1")
        val botAtt = GoatBotDraftAttachment("b1", "a.png", "image/png", 128L)
        assertTrue(bot.uploadAttachments(listOf(botAtt)) is M4CResult.Failure)
        assertTrue(bot.sendMessageWithAttachments("hello", listOf(botAtt)) is M4CResult.Failure)

        // P1-2c: setThreadPersistenceEnabled propagates change_thread failure without mutating state
        assertTrue(live.setThreadPersistenceEnabled(threadKey, true) is CoreValueResult.Failure)
        val afterFailedPersist = live.getThreadPersistenceState(threadKey) as CoreValueResult.Success
        assertFalse("Failed change_thread must not flip cached persistence state", afterFailedPersist.value.enabled)

        // P1-2d: cloud, voice, web-session, test-notification, and reconnect propagate honestly
        assertTrue(live.refreshCloudAccount() is CoreValueResult.Success)
        assertTrue(live.signInCloudAccount() is CoreValueResult.Failure)
        assertEquals(CoreActionResult.Accepted, live.signOutCloudAccount())
        assertTrue(live.consumeUsageResetCredit("env-hub-1", "acc-1", null) is CoreValueResult.Failure)
        assertTrue(live.settingsSuite.revokeWebSession("s1") is M4CResult.Failure)
        assertTrue(live.settingsSuite.revokeAllWebSessions() is M4CResult.Failure)
        assertTrue(live.settingsSuite.sendTestNotification() is M4CResult.Failure)
        assertTrue(live.settingsSuite.loadVoiceModels("env-hub-1") is M4CResult.Failure)
        assertTrue(
            "reconnectMachine must propagate Unavailable error instead of returning Success",
            live.settingsSuite.reconnectMachine("missing-host-id") is M4CResult.Failure,
        )
        assertTrue(
            "reconnectEnvironment must propagate Unavailable error instead of returning Success",
            live.settingsSuite.reconnectEnvironment("missing-host-id") is M4CResult.Failure,
        )
    }

    private fun assertNotEqualsNotAttached(result: CoreValueResult<*>) {
        if (result is CoreValueResult.Failure) {
            assertFalse("Must not return HOST_CALL_NOT_ATTACHED: ${result.message}", result.message == HOST_CALL_NOT_ATTACHED)
        }
    }
}
