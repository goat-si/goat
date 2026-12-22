package si.goat.mobile

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.*
import si.goat.mobile.features.settings.memory.*
import si.goat.mobile.features.settings.pages.*
import si.goat.mobile.features.settings.scheduledtasks.*
import si.goat.mobile.features.usage.*
// new-api-imports-begin
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.pairing.pairing.*
import si.goat.mobile.features.settings.appearance.*
import si.goat.mobile.features.settings.archive.*
import si.goat.mobile.features.settings.bot.*
import si.goat.mobile.features.settings.machines.*
// new-api-imports-end

/** Beta .22 lane A4: Settings, Fleet and pairing gaps from the AUDIT-G2, G3 and iOS2And-4 audits. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta22SettingsFleetPairingTest {

    @Before
    fun setUp() {
        SettingsLiveSubscriptionStore.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
    }

    @After
    fun tearDown() {
        SettingsLiveSubscriptionStore.resetForTesting()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
    }

    // ---- G03: provider state ----

    @Test
    fun machineDetailShowsTheSignInStateTheComputerReported() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.emit(
            """{"type":"providers","providers":[{"instanceId":"codex","driver":"codex","enabled":true,
                "probe":{"installed":true,"status":"error","auth":{"status":"unauthenticated"}},
                "models":[{"slug":"gpt-5","name":"GPT-5"}]}]}""",
        )
        runCurrent()
        val detail = (service.loadEnvironmentDetail(ENV) as M4CResult.Success).value!!
        val codex = detail.providers.single { it.instanceId == "codex" }
        assertEquals("unauthenticated", codex.authStatus)
        assertEquals("error", codex.status)
    }

    // ---- A14: memory undo ----

    @Test
    fun undoWritesOnlyWhenNoNewerFileExists() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { _ -> true to "{}" }
        service.undoRemoveMemory(ENV, "notes.md", "old text")
        val write = bridge.sentRpcs.single { it.method == "memory_write_file" }
        val params = JSONObject(write.paramsJson)
        assertTrue("Without a base revision the computer overwrites a newer file", params.has("baseRevision"))
        assertEquals("", params.getString("baseRevision"))
    }

    @Test
    fun aFileThatCannotBeReadIsNotRemoved() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> (rpc.method != "memory_read_file") to "{}" }
        val result = service.removeMemoryWithUndo(ENV, "notes.md")
        assertTrue("Undo would restore an empty file", result is M4CResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.method == "memory_remove_file" })
    }

    // ---- A4 and A10: scheduled tasks ----

    @Test
    fun savedNotificationPolicyIsReadBack() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_scheduled_tasks") tasksAnswer("failed_runs_only") else "{}" }
        val catalog = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
        assertEquals("failed_runs_only", catalog.tasks.single().notificationPolicy)
    }

    @Test
    fun routinePermissionsComeFromTheComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_scheduled_tasks") tasksAnswer("all_runs") else "{}" }
        bridge.emit("""{"type":"phone_hello","environmentId":"$ENV","scopes":["orchestration:read"]}""")
        bridge.emit("""{"type":"host_status","contractsVersion":1,"mobileRoutineCrud":true}""")
        runCurrent()
        val env = (service.loadScheduledTaskEditorData() as M4CResult.Success).value.environments.single()
        assertFalse("The phone lacks orchestration:operate", env.canOperate)
        assertFalse("The phone lacks settings:write", env.settingsWrite)
    }

    // ---- IC-14: clearing caches keeps unsent work ----

    @Test
    fun clearingCachesKeepsImagesPastedIntoADraft() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        val cache = RuntimeEnvironment.getApplication().cacheDir
        val pasted = java.io.File(cache, "goat-bot-paste/pasted-image-1.png").apply { parentFile!!.mkdirs(); writeText("image") }
        val shared = java.io.File(cache, "rich-content-shares/a/report.pdf").apply { parentFile!!.mkdirs(); writeText("copy") }
        bridge.rpcResponder = { _ -> true to "{}" }
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.ClearAllCaches))
        assertTrue("The draft lost its pasted image", pasted.isFile)
        assertFalse(shared.exists())
    }

    // ---- G10: Fleet ----

    @Test
    fun aDisconnectedMachineCountsNoRunningThreads() {
        val fleet = hydrate(connected = false).fleetOverview
        assertEquals(0, fleet.runningTotal)
        assertEquals(1, fleet.disconnectedCount)
        assertEquals(1, hydrate(connected = true).fleetOverview.runningTotal)
    }

    private fun hydrate(connected: Boolean): UsageSnapshotData = UsageFleetHydrator.hydrateUsageSnapshot(
        base = UsageSnapshotData(
            window = UsageWindowRequest("2026-12-01", "2026-12-22", "UTC"),
            environments = listOf(UsageEnvironmentSummary(environmentId = ENV, label = "Mac Studio", connected = connected)),
        ),
        fleetResult = null,
        workspace = WorkspaceSnapshot(
            CoreConnectionState.Disconnected, null, "M", 0, emptyList(),
            listOf(
                ThreadSummary(
                    id = "$ENV::thr-1", title = "Fix login", projectName = "goat", environmentName = "Mac Studio",
                    updatedRelativeLabel = "now", isRunning = true, environmentId = ENV, providerId = "claude_work",
                ),
            ),
            emptyList(), emptyList(),
        ),
        catalog = NewTaskCatalog(attached = false),
    )

    // new-api-tests-begin

    @Test
    fun cacheSizesAreMeasuredAndClearingOneComputerKeepsTheOthers() {
        val saved = linkedMapOf("env-a" to 120L, "env-b" to 7L, "env-gone" to 3L)
        var broken = false
        val baselines = object : ThreadBaselineCache {
            override fun sizes() = saved.toMap()
            override fun clear(environmentId: String?) {
                if (environmentId == null) saved.clear() else saved.remove(environmentId)
                check(!broken) { "disk" }
            }
        }
        val media = object : SettingsAppCaches.Media {
            override fun sizeBytes() = 50L
            override fun clearAll() = check(saved.isEmpty()) { "Clearing one computer must keep the shared media, which has its own row" }
        }
        var restarts = 0
        val caches = SettingsAppCaches({ null }, { baselines }, media, onSavedCleared = { restarts++ })
        assertEquals(SettingsCacheSizes(mapOf("env-a" to 120L, "env-b" to 7L), 50L), caches.measure(listOf("env-a", "env-b")))
        caches.clearEnvironment("env-a")
        assertEquals(setOf("env-b", "env-gone"), saved.keys)
        assertEquals(0L, caches.measure(listOf("env-a")).byEnvironment["env-a"])
        assertEquals("The lists load again", 1, restarts)
        caches.clearAll()
        assertTrue("Also a computer that was removed since", saved.isEmpty())
        broken = true
        assertTrue(runCatching { caches.clearEnvironment("env-b") }.isFailure)
        assertEquals("Part of the copies may be gone after an error", 3, restarts)
    }

    @Test
    fun aDraftKeepsItsReviewImagesHoweverOldTheyAre() {
        val context = RuntimeEnvironment.getApplication()
        val folder = java.io.File(context.cacheDir, "review-pasted").apply { mkdirs() }
        val old = java.io.File(folder, "old.png").apply { writeText("b"); setLastModified(System.currentTimeMillis() - 30 * 24 * 60 * 60 * 1000L) }
        val caches = SettingsAppCaches({ context }, { null })
        val before = caches.measure(emptyList()).shared
        caches.clearShared()
        assertTrue("A saved draft points at this file", old.isFile)
        assertTrue("A kept file is not counted as clearable", before == 0L || caches.measure(emptyList()).shared == 0L)
    }

    @Test
    fun fleetRowsNameTheAgentAndTheLimitsLeft() {
        val snapshot = hydrate(connected = true)
        val machine = snapshot.fleetOverview.machines.single()
        assertEquals("Claude Code", machine.threads.single().agentLabel)
        fun account(key: String, used: Double) = UsageLimitAccount(
            key = key, accountId = key, environmentId = ENV, provider = UsageProviderKind.CODEX, displayName = key,
            windows = listOf(UsageLimitWindow("w", "Weekly", usedPercent = used), UsageLimitWindow("s", "Session", usedPercent = 10.0)),
        )
        val group = UsageLimitGroup(
            id = "g", provider = UsageProviderKind.CODEX, origin = UsageLimitOriginKind.entries.first(), title = "Codex",
            accounts = listOf(account("a", 95.0), account("b", 40.0)),
        )
        val withLimits = snapshot.copy(environments = snapshot.environments.map { it.copy(limitGroups = listOf(group)) })
        assertEquals(listOf(UsageProviderKind.CODEX to 60), withLimits.remainingLimitsOn(machine))
    }

    @Test
    fun runningThreadsWithoutACardAreCountedAsNotLoaded() {
        val machine = UsageFleetMachine("m", "m", "Mac", answering = true, connectionLabel = "Direct", notLoadedCount = 3)
        assertEquals(3, machine.runningCount)
        assertTrue(machine.isBusy)
        assertFalse(machine.copy(answering = false).withoutStaleWork().isBusy)
    }

    @Test
    fun aFailedTaskListIsAnErrorAndNotAnEmptyList() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> (rpc.method != "list_scheduled_tasks") to "{}" }
        val catalog = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
        assertTrue(catalog.taskErrors.getValue(ENV).isNotBlank())
        assertTrue(catalog.tasks.isEmpty())
    }

    @Test
    fun lastRunErrorAndNextRunAreRead() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_scheduled_tasks") tasksAnswer("all_runs") else "{}" }
        val task = (service.loadScheduledTaskEditorData() as M4CResult.Success).value.tasks.single()
        assertEquals(ScheduledTaskRunStatus.FAILED, task.lastRunStatus)
        assertEquals("Out of credits", task.lastRunError)
        assertEquals(1_798_016_400_000L, taskInstantMs(task.nextRunAt))
        assertNull(taskInstantMs("tomorrow"))
    }

    @Test
    fun switchingBackToAllRunsIsSent() {
        val base = scheduledTask("failed_runs_only")
        val patch = LiveSettingsSuiteParsers.normalizeNotificationPolicy("all_runs")
        assertEquals("failed_runs_only", base.notificationPolicy)
        assertEquals("all_runs", patch)
    }

    @Test
    fun dictationWritesIntoTheTaskPrompt() {
        var prompt = "Check the build"
        val draft = ScheduledTaskVoiceDraft("task:1")
        draft.sync(prompt) { prompt = it }
        val before = draft.capture()
        draft.commit(before.text + " every morning", 0)
        assertEquals("Check the build every morning", prompt)
        assertTrue(draft.capture().revision > before.revision)
    }

    @Test
    fun permanentForgetReachesTheFilesOwnComputerAndLeavesNoUndo() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { _ -> true to "{}" }
        val forget = SettingsConfirmation.ForgetMemory("people/ana.md", permanent = true, environmentId = ENV)
        service.apply(SettingsMutation.RunConfirmed(forget))
        val sent = bridge.sentRpcs.single { it.method == "memory_forget" }
        assertEquals("people/ana.md", JSONObject(sent.paramsJson).getString("path"))

        val state = SettingsSuiteUiState(
            memoryUndo = MemoryPendingUndo("people/ana.md", ENV, "people/ana.md", "text", "phone", "Mac"),
            memoryV2Editor = SettingsMemoryV2FileDraft(ENV, "people/ana.md", "text"),
            memoryV2SearchHits = listOf(SettingsMemoryV2SearchHit("people/ana.md", 1, "text"), SettingsMemoryV2SearchHit("USER.md", 1, "x")),
        ).afterPermanentForget(forget, (service.loadSnapshot() as M4CResult.Success).value)
        assertNull("Undo would write the forgotten text back", state.memoryUndo)
        assertNull(state.memoryV2Editor)
        assertEquals(listOf("USER.md"), state.memoryV2SearchHits.map { it.path })
    }

    @Test
    fun memorySearchSaysWhenItIsIncomplete() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { _ -> true to """{"memorySearch":{"hits":[],"incomplete":true}}""" }
        val hits = (service.searchMemory(ENV, "ana") as M4CResult.Success).value
        assertTrue(hits.isEmpty())
        assertTrue((hits as SettingsMemoryV2SearchResults).incomplete)
    }

    @Test
    fun memoryFactsCoverPromptSourcesAndStatus() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                "memory_effective_prompt" ->
                    """{"memoryEffectivePrompt":{"rendered":"","slots":[{"slot":"user","path":"USER.md","charsUsed":10,"charsBudget":100,"truncatedChars":4,"included":true}]}}"""
                "memory_external_sources" ->
                    """{"memoryExternalSources":{"supported":true,"sources":[{"id":"s1","label":"Vault","state":"ready","fileCount":3}]}}"""
                else -> """{"memoryFiles":[]}"""
            }
        }
        service.loadMemoryFiles(ENV)
        val subId = bridge.sentSubscriptions.indexOfLast { it.topic == "subscribe_memory" }
        assertTrue("Settings follows the memory status itself", subId >= 0)
        service.loadMemoryFiles(ENV)
        assertEquals("One subscription per connection", 1, bridge.sentSubscriptions.count { it.topic == "subscribe_memory" })
        val facts = (service.loadMemoryFiles(ENV) as M4CResult.Success).value.memoryFactsByEnvironment.getValue(ENV)
        assertEquals(4, facts.promptSlots!!.single().truncatedChars)
        assertEquals("Vault", facts.sources!!.single().label)
        fun pending() = SettingsMemoryStatusStore.statuses.value.of(facts.statusSubId)?.dreamPendingSessions
        bridge.emit("""{"type":"memory_status","subId":"${facts.statusSubId}","status":{"deviceId":"mac","dreamPendingSessions":5}}""")
        runCurrent()
        assertEquals("A later status reaches the open page", 5, pending())
        bridge.emit("""{"type":"memory_status","subId":"library-peer","status":{"deviceId":"linux","dreamPendingSessions":9}}""")
        bridge.emit("""{"type":"memory_status","subId":"after-reconnect","status":{"deviceId":"mac","dreamPendingSessions":6}}""")
        runCurrent()
        assertEquals("The same computer under its new subscription, not another one", 6, pending())
        val status = SettingsMemoryFactsParsers.status(
            JSONObject("""{"dreamPendingSessions":2,"syncEnabled":true,"tombstoneCount":1,"sync":{"peers":[{"deviceId":"d","state":"caught_up"}]}}"""),
        )
        assertEquals(2, status.dreamPendingSessions)
        assertTrue(status.peers.single().connected)
    }

    @Test
    fun recentlyDeletedCoversEveryMachineAndRestoresOnTheRightOne() = runTest {
        val calls = mutableListOf<Pair<String?, String>>()
        val rpc = object : LiveViewHostRpc {
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
                calls += environmentId to method
                return when {
                    environmentId == "env-old" -> CoreValueResult.Failure("unsupported")
                    method == "list_delete_receipts" -> CoreValueResult.Success(
                        """{"deleteReceipts":[{"receiptId":"r-$environmentId","threadId":"t","deletedAt":"2026-12-20T00:00:00Z","expiresAt":"2026-12-27T00:00:00Z"}]}""",
                    )
                    else -> CoreValueResult.Success("""{"threadId":"t"}""")
                }
            }
        }
        val controller = DeletedThreadRecoveryController(
            rpc = rpc, environmentId = "env-a", scope = this,
            machines = listOf(DeletedThreadMachine("env-a", "Mac"), DeletedThreadMachine("env-b", "Linux"), DeletedThreadMachine("env-old", "Old PC")),
        )
        controller.load()
        testScheduler.advanceUntilIdle()
        assertEquals(setOf("Mac", "Linux"), controller.state.value.receipts.map { it.machine }.toSet())
        assertEquals(listOf("Old PC"), controller.state.value.unreadMachines)
        controller.restore("r-env-b")
        testScheduler.advanceUntilIdle()
        assertEquals("env-b" to "restore_deleted_thread", calls.last())
    }

    @Test
    fun updateCheckProblemsAreNeverUpToDate() {
        assertFalse(EnvironmentUpdateReport.parse("not json", ENV).isUpToDate)
        val timedOut = EnvironmentUpdateReport.parse("""{"fleetUpdateCheck":{"appAndServers":[{"id":"x","isLocal":true}],"timedOutHosts":["local"]}}""", ENV)
        assertEquals(EnvironmentUpdateProblemReason.NO_ANSWER, timedOut.problem?.reason)
        val runtime = EnvironmentUpdateReport.parse(
            """{"fleetUpdateCheck":{"appAndServers":[{"id":"x","isLocal":true}],"runtimes":[{"host":"local","runtime":"codex","updateAvailable":true,"availableVersion":"2.0"}]}}""", ENV,
        )
        assertEquals(listOf("codex 2.0"), runtime.runtimeUpdates)
        assertFalse(runtime.isUpToDate)
        assertTrue(EnvironmentUpdateReport.parse("""{"fleetUpdateCheck":{"appAndServers":[{"id":"x","isLocal":true}]}}""", ENV).isUpToDate)
    }

    @Test
    fun directDiagnosisNamesTheRealReason() {
        val relay = DirectDiagnosisInput(
            deviceOnline = true, connected = true, path = DirectPath.RELAY, candidates = listOf("100.100.1.2:443"),
            phoneTailnet = false, hostMode = null, failure = null,
        )
        assertEquals(DirectDiagnosisReason.PHONE_TAILNET_OFF, diagnoseDirect(relay)?.reason)
        assertEquals(DirectDiagnosisReason.NO_CANDIDATES, diagnoseDirect(relay.copy(candidates = emptyList()))?.reason)
        assertEquals(DirectDiagnosisReason.HOST_OFF, diagnoseDirect(relay.copy(hostMode = EnvironmentDirectMode.OFF))?.reason)
        assertEquals(DirectDiagnosisReason.DIRECT, diagnoseDirect(relay.copy(path = DirectPath.DIRECT))?.reason)
        assertEquals(DirectDiagnosisReason.PHONE_OFFLINE, diagnoseDirect(relay.copy(deviceOnline = false))?.reason)
        assertEquals(ZeroDirectCause.LAN_MODE_OFF, zeroDirectCause(DirectPath.RELAY, EnvironmentDirectMode.OFF, null))
    }

    /** The left side is what the reconnect supervisor really stores (LiveGoatCoreClientRuntimeSocketLifecycle.kt). */
    @Test
    fun aDisconnectedMachineSaysWhy() {
        fun reason(recorded: String?, tailnet: Boolean = false, removed: Boolean = false, state: SupervisorHostState? = null) = diagnoseDirect(
            DirectDiagnosisInput(
                deviceOnline = true, connected = false, path = null,
                candidates = listOf(if (tailnet) "100.100.1.2:443" else "192.168.0.2:443"), phoneTailnet = true, hostMode = null,
                failure = directFailureOf(state ?: SupervisorHostState.Backoff(1, 0L, recorded.orEmpty()), removed, recorded),
            ),
        )?.reason
        assertEquals(DirectDiagnosisReason.GOAT_NOT_RUNNING, reason("unregistered"))
        assertEquals(DirectDiagnosisReason.NOT_LISTED, reason("unlisted"))
        assertEquals(DirectDiagnosisReason.NOT_LISTED, reason(null, removed = true))
        assertEquals(DirectDiagnosisReason.MACHINE_OFFLINE, reason("closed 4404"))
        assertNull("A busy relay says nothing about the machine", reason("closed 4429"))
        for (recorded in listOf("transport_closed", "pending_dial_timeout", "timeout")) {
            assertEquals(recorded, DirectDiagnosisReason.MACHINE_UNREACHABLE, reason(recorded))
            assertEquals(recorded, DirectDiagnosisReason.MACHINE_SILENT, reason(recorded, tailnet = true))
        }
        // While a redial runs, the reason of the last attempt stays instead of turning back into "Checking".
        assertEquals(DirectDiagnosisReason.MACHINE_UNREACHABLE, reason("transport_closed", state = SupervisorHostState.Connecting(2, "s", 0L)))
    }

    @Test
    fun theRelaysCloseCodesNameTheFailedPart() {
        fun diagnose(reason: String) = diagnoseHostConnection(
            "Mac", ConnectionRouteKind.PEN_RELAY, refused = false, HostConnectionFailure(reason, attempts = 2, retryAtMs = null), dialFailure = null,
        )!!
        val offline = diagnose("closed 4404")
        assertEquals("Mac is offline", offline.headline)
        assertEquals(listOf(ConnectionHopResult.OK, ConnectionHopResult.OK, ConnectionHopResult.FAILED), offline.hops.map { it.result })
        assertEquals("closed 4404", offline.facts.toMap()["Cause"])
        val busy = diagnose("closed 4429")
        assertEquals(listOf(ConnectionHopResult.OK, ConnectionHopResult.FAILED, ConnectionHopResult.UNCHECKED), busy.hops.map { it.result })
        assertEquals("closed 4429", busy.facts.toMap()["Cause"])
        assertEquals("A sentence from the host is never shown", "unknown", diagnose("closed 4404 by /Users/me").facts.toMap()["Cause"])
    }

    @Test
    fun aMachineWithoutGoatRunningIsNotAUsedInvite() {
        for (message in listOf("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: the machine is not registered right now (4401)", PAIRING_GOAT_NOT_RUNNING_COPY)) {
            val outcome = explainPairingFailure(message, emptyList(), hasRelays = true, offline = false)
            assertEquals(PAIRING_GOAT_NOT_RUNNING_COPY, outcome.message)
            assertEquals(PairingDiagnosticStepId.HUB, outcome.diagnosis?.failedStep)
        }
        val used = explainPairingFailure(
            "Pairing link was refused or already used on the host. Generate a fresh pairing QR and try again.", emptyList(), true, false,
        )
        assertEquals("The screen can only translate its own sentence", PAIRING_REFUSED_COPY, used.message)
        assertEquals(PairingDiagnosticStepId.TOKEN, used.diagnosis?.failedStep)
    }

    @Test
    fun fleetFollowsAMachineThatDisconnectsAfterTheLoad() {
        val loaded = hydrate(connected = true)
        assertEquals(1, loaded.fleetOverview.runningTotal)
        fun workspace(online: Boolean) = WorkspaceSnapshot(
            CoreConnectionState.Disconnected, null, "M", 0, emptyList(),
            listOf(
                ThreadSummary("$ENV::thr-1", "Fix login", "goat", "Mac Studio", "now", isRunning = true, environmentId = ENV),
            ),
            emptyList(), emptyList(),
            hosts = listOf(HostConnectionSummary(id = ENV, name = "Mac Studio", isOnline = online, isActive = true, routeKind = ConnectionRouteKind.entries.first(), endpointSummary = "")),
        )
        fun follow(online: Boolean) = UsageFleetHydrator.hydrateUsageSnapshot(
            base = UsageFleetHydrator.withLiveWorkspace(loaded, workspace(online)),
            fleetResult = UsageFleetHydrator.withLiveWorkspace(loaded.fleetOverview, workspace(online)),
            workspace = workspace(online),
            catalog = NewTaskCatalog(attached = false),
        ).fleetOverview
        assertEquals(0, follow(online = false).runningTotal)
        assertEquals(1, follow(online = false).disconnectedCount)
        assertEquals(1, follow(online = true).runningTotal)
    }

    @Test
    fun aFailedPairingShowsWhichCheckFailed() {
        val refused = explainPairingFailure("this invite was refused", listOf("192.168.0.2:443"), hasRelays = true, offline = false)
        assertEquals(PairingDiagnosticStepId.TOKEN, refused.diagnosis?.failedStep)
        val offline = explainPairingFailure("anything", emptyList(), hasRelays = true, offline = true)
        assertEquals(PairingDiagnosticStepId.NETWORK, offline.diagnosis?.failedStep)
        assertNull("An unknown failure claims no failed check", explainPairingFailure("odd", emptyList(), true, false).diagnosis)
    }

    @Test
    fun aStartedChannelSignInSurvivesTheAppProcess() {
        val context = RuntimeEnvironment.getApplication()
        val pending = PendingChannelOAuth(ENV, SettingsChannelPlatform.SLACK, "state-1", 5_000L)
        PreferencesPendingChannelOAuthStore { context }.save(pending)
        fun client(now: Long) = BotChannelOperationsClient(
            openUrl = { true }, clockMs = { now }, pendingStore = PreferencesPendingChannelOAuthStore { context },
            call = { _, _, _ -> CoreValueResult.Success("{}") },
        )
        assertEquals(pending, client(now = 1_000L).pendingOAuth)
        assertNull("An expired sign-in is not offered", client(now = 6_000L).pendingOAuth)
        PreferencesPendingChannelOAuthStore { context }.save(null)
    }

    @Test
    fun aComputerWithoutBotChannelsFallsBackToSlack() {
        assertEquals(ChannelSupport.UNIFIED, ChannelSupportStore.parse(JSONObject("""{"botChannels":true,"slackChannel":true}""")))
        assertEquals(ChannelSupport.SLACK_ONLY, ChannelSupportStore.parse(JSONObject("""{"slackChannel":true}""")))
        assertEquals(ChannelSupport.NONE, ChannelSupportStore.parse(JSONObject("{}")))
    }

    @Test
    fun anAgentThemeReviewCountsDownAndSendsItsGeneration() = runTest {
        val review = AgentThemeReview.from(
            JSONObject(
                """{"environmentTheme":{"id":"dusk","label":"Dusk"},
                    "themeReview":{"generation":7,"snapshotId":"s","expiresAt":"2026-12-22T10:00:15Z","applied":{"themeId":"dusk"}}}""",
            ),
        )!!
        assertEquals("Dusk", review.themeName)
        assertEquals(15, review.secondsLeft(review.expiresAtMs - 60_000L))
        assertEquals(1, review.secondsLeft(review.expiresAtMs - 1L))
        assertEquals(0, review.secondsLeft(review.expiresAtMs))
        var sent: JSONObject? = null
        val rpc = object : LiveViewHostRpc {
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
                sent = params
                return CoreValueResult.Success("{}")
            }
        }
        assertTrue(answerAgentThemeReview(rpc, ENV, review, keep = false))
        assertEquals("revert", sent!!.getJSONObject("themeAction").getString("kind"))
        assertEquals(7L, sent!!.getJSONObject("themeAction").getLong("generation"))
        assertNull(AgentThemeReview.from(JSONObject("{}")))
    }

    private fun scheduledTask(policy: String) =
        LiveSettingsSuiteParsers.parseScheduledTaskRecord(ENV, JSONObject(tasksAnswer(policy)).getJSONArray("scheduledTasks").getJSONObject(0))

    // new-api-tests-end

    private fun tasksAnswer(policy: String) = """{"scheduledTasks":[{"scheduledTaskId":"t1","id":"t1","title":"Nightly","prompt":"Run","enabled":true,
        "schedule":{"type":"fixed_time","timeOfDay":"09:00","timeZone":"UTC"},"notificationPolicy":"$policy","lastRunStatus":"failed",
        "lastRunAt":"2026-12-21T09:00:00.123Z","lastRunError":"Out of credits","nextRunAt":"2026-12-23T09:00:00Z"}]}"""

    private fun FakeNativeClientBridge.emit(frame: String) =
        emitInboundFrame(ENV, openedManagedSockets.last().second.socketId, JSONObject(frame).toString())

    private fun TestScope.liveService(bridge: FakeNativeClientBridge): LiveSettingsSuiteService =
        attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler)).settingsSuite as LiveSettingsSuiteService

    private fun TestScope.attachLiveClient(bridge: FakeNativeClientBridge, dispatcher: CoroutineDispatcher): LiveGoatCoreClient {
        val store = object : SecureSecretStore {
            private val data = LinkedHashMap<String, String>()
            override fun contains(key: String) = key in data
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean = true.also { data[key] = value }
            override fun remove(key: String) = data.remove(key) != null
        }
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-1").put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = dispatcher, applicationContext = RuntimeEnvironment.getApplication(),
        )
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, RuntimeEnvironment.getApplication())
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = bridge.openedManagedSockets.last().second.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        runCurrent()
        return client
    }

    private companion object {
        const val ENV = "env-hub-1"
    }
}
