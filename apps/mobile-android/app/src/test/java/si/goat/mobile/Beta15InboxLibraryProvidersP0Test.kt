package si.goat.mobile

import android.Manifest
import android.app.NotificationManager
import android.os.Build
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PhoneAlertPreferences
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.devtools.files.WorkspaceFileRichKind
import si.goat.mobile.features.devtools.files.WorkspaceFileRichSupport
import si.goat.mobile.features.devtools.files.WorkspaceRichMediaState
import si.goat.mobile.features.inbox.DecisionHistoryQuery
import si.goat.mobile.features.inbox.DecisionStatus
import si.goat.mobile.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.LiveReviewDecisionsRepository
import si.goat.mobile.features.inbox.inboxActionableBadgeCount
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsDecisionState
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsProviderAccount
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ControlIds
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryRun
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Retention
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Tab
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures
import java.io.File

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [Build.VERSION_CODES.TIRAMISU])
class Beta15InboxLibraryProvidersP0Test {

    @After
    fun tearDown() {
        GoatPushMessageHandler.resetForegroundCheckForTests()
        GoatPushMessageHandler.resetTokenProviderForTests()
    }

    // ---- P0 S3-01: Real Decision History (decision_list RPC) ----

    @Test
    fun p0_s3_01_liveSettingsAndRepositoryDecisionHistoryFetchRealClosedDecisionsViaDecisionListRpc() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val decisionPayload = JSONObject()
            .put(
                "items",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("id", "dec-open-1")
                            .put("source", "decision")
                            .put("title", "Deploy canary?")
                            .put("context", "Canary build ready.")
                            .put("requiredProfile", "owner")
                            .put("status", "open")
                            .put("humanRequired", true)
                            .put("from", JSONObject().put("environmentId", "env-1").put("host", "mac-studio")),
                    )
                    .put(
                        JSONObject()
                            .put("id", "dec-closed-1")
                            .put("source", "decision")
                            .put("title", "Ship Beta .15?")
                            .put("context", "All P0 checks passed.")
                            .put("requiredProfile", "owner")
                            .put("status", "answered")
                            .put("answer", "yes")
                            .put("answeredByLabel", "Jun")
                            .put("humanRequired", true)
                            .put(
                                "options",
                                JSONArray().put(JSONObject().put("id", "yes").put("label", "Ship it").put("consequence", "")),
                            )
                            .put("from", JSONObject().put("environmentId", "env-1").put("host", "mac-studio")),
                    )
                    .put(
                        JSONObject()
                            .put("id", "dec-expired-1")
                            .put("source", "decision")
                            .put("title", "Old rollout window")
                            .put("context", "Expired overnight.")
                            .put("requiredProfile", "operator")
                            .put("status", "expired")
                            .put("humanRequired", false)
                            .put("from", JSONObject().put("environmentId", "env-1").put("host", "mac-studio")),
                    ),
            )
            .put("truncated", false)
            .put("unavailableHosts", JSONArray())
            .toString()

        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { req ->
                when (req.method) {
                    "decision_list" -> true to decisionPayload
                    else -> true to "{}"
                }
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = dispatcher)
        connectHost(bridge, "env-1")

        // 1. LiveSettingsSuiteService queries decision_list with status omitted when includeClosed = true
        val service = client.settingsSuite
        val refreshed = service.refreshDecisions(includeClosed = true)
        assertTrue("refreshDecisions should succeed", refreshed is M4CResult.Success<*>)
        val decisionRpc = bridge.sentRpcs.lastOrNull { it.method == "decision_list" }
        assertNotNull("refreshDecisions(includeClosed = true) must invoke real decision_list RPC", decisionRpc)
        assertFalse("includeClosed = true must omit status filter", JSONObject(decisionRpc!!.paramsJson).has("status"))

        val snapshot = (refreshed as M4CResult.Success<SettingsSuiteSnapshot>).value
        val closed = snapshot.decisions.firstOrNull { it.id == "dec-closed-1" }
        val expired = snapshot.decisions.firstOrNull { it.id == "dec-expired-1" }
        assertNotNull("Closed answered decision from decision_list must be returned", closed)
        assertEquals(SettingsDecisionState.ANSWERED, closed?.state)
        assertEquals("Ship it", closed?.answer)
        assertEquals("Jun", closed?.answeredBy)
        assertNotNull("Expired decision from decision_list must be returned", expired)
        assertEquals(SettingsDecisionState.EXPIRED, expired?.state)

        // 2. LiveReviewDecisionsRepository feeds real closed decisions into DecisionHistoryScreen
        val repo = LiveReviewDecisionsRepository(client)
        val pageRes = repo.loadDecisions(DecisionHistoryQuery.of("env-1", includeClosed = true))
        assertTrue("LiveReviewDecisionsRepository must succeed", pageRes.isSuccess)
        val page = pageRes.getOrThrow()
        assertEquals(3, page.items.size)
        assertEquals(DecisionStatus.ANSWERED, page.items.first { it.id == "dec-closed-1" }.status)
        assertEquals(DecisionStatus.EXPIRED, page.items.first { it.id == "dec-expired-1" }.status)
    }

    // ---- P0 S3-03: Inbox Badge Excludes Parent-Routed Items ----

    @Test
    fun p0_s3_03_inboxBadgeCountExcludesParentRoutedItemsAndWorkspaceShellUsesIt() {
        val mixed = InboxQueueSnapshot(
            items = listOf(
                queueItem("p1", routedToAgent = false),
                queueItem("a1", routedToAgent = true),
                queueItem("p2", routedToAgent = false),
                queueItem("a2", routedToAgent = true),
                queueItem("a3", routedToAgent = true),
            ),
        )
        assertEquals("Actionable badge count must exclude parent-routed items", 2, inboxActionableBadgeCount(mixed))
        assertEquals(
            "All parent-routed items must yield 0 badge count",
            0,
            inboxActionableBadgeCount(InboxQueueSnapshot(items = listOf(queueItem("a1", routedToAgent = true)))),
        )

        val shellSource = readMainSource("navigation/WorkspaceShell.kt")
        assertFalse(
            "WorkspaceShell must not use raw inboxQueue.items.size for Inbox badge counts",
            shellSource.contains("it.items.size") || shellSource.contains("inboxQueue.value.items.size"),
        )
        assertTrue(
            "WorkspaceShell must use inboxActionableBadgeCount",
            shellSource.contains("inboxActionableBadgeCount"),
        )
    }

    // ---- P0 S3-04: Remove Forced BiometricPrompt on Routine Inbox Approvals ----

    @Test
    fun p0_s3_04_routineInboxApprovalDoesNotForceBiometricWhileSensitivePolicyStillEnforces() = runTest(UnconfinedTestDispatcher()) {
        val dispatched = mutableListOf<Pair<InboxRequestRef, String>>()
        val routineItem = queueItem("appr-routine-1", routedToAgent = false, requiresBiometric = false)
        val sensitiveItem = queueItem("appr-secret-1", routedToAgent = false, requiresBiometric = true)
        val fakeClient = object : InboxQueueClient {
            override val inboxQueue: StateFlow<InboxQueueSnapshot> =
                MutableStateFlow(InboxQueueSnapshot(items = listOf(routineItem, sensitiveItem)))

            override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
                dispatched += ref to decision
                return CoreActionResult.Accepted
            }

            override suspend fun answerInboxQuestions(
                ref: InboxRequestRef,
                answers: Map<String, si.goat.mobile.features.inbox.InboxQuestionAnswer>,
            ): CoreActionResult = CoreActionResult.Accepted
        }

        var promptCount = 0
        val countingUnavailable = InboxBiometricAuthorizer {
            promptCount += 1
            InboxBiometricOutcome.Unavailable("No biometrics enrolled")
        }
        val vm = InboxQueueViewModel(
            client = fakeClient,
            scope = backgroundScope,
            biometricAuthorizer = countingUnavailable,
        )

        // Routine approval bypasses BiometricPrompt and succeeds immediately
        assertFalse(routineItem.requiresBiometricPolicy())
        assertTrue(vm.approve(routineItem, "accept", grouped = false))
        runCurrent()
        assertEquals("Routine approval must NOT invoke BiometricPrompt", 0, promptCount)
        assertEquals("Routine approval must dispatch respondInboxApproval", 1, dispatched.size)
        assertNull(vm.actions.value.errors[routineItem.id])

        // Default FailClosedInboxBiometricAuthorizer also must NOT block routine approvals
        val vmFailClosed = InboxQueueViewModel(
            client = fakeClient,
            scope = backgroundScope,
            biometricAuthorizer = FailClosedInboxBiometricAuthorizer(),
        )
        assertTrue(vmFailClosed.approve(routineItem, "acceptForSession", grouped = false))
        runCurrent()
        assertEquals(2, dispatched.size)

        // Explicit sensitive/secret policy approval MUST invoke BiometricPrompt and fail closed when unavailable
        assertTrue(sensitiveItem.requiresBiometricPolicy())
        assertTrue(vm.approve(sensitiveItem, "accept", grouped = false))
        runCurrent()
        assertEquals("Sensitive policy approval MUST invoke BiometricPrompt", 1, promptCount)
        assertEquals("Unavailable biometric must block sensitive approval", 2, dispatched.size)
        assertNotNull(vm.actions.value.errors[sensitiveItem.id])
    }

    // ---- P0 S4-01: Workspace File Viewer Binary/Rich File Support ----

    @Test
    fun p0_s4_01_workspaceFileViewerLoadsRichBinaryMediaAndClassifiesRichFormats() = runTest(UnconfinedTestDispatcher()) {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        assertEquals(WorkspaceFileRichKind.IMAGE, WorkspaceFileRichSupport.classify("shots/demo.png"))
        assertEquals(WorkspaceFileRichKind.SVG, WorkspaceFileRichSupport.classify("icons/logo.svg"))
        assertEquals(WorkspaceFileRichKind.PDF, WorkspaceFileRichSupport.classify("docs/spec.pdf"))
        assertEquals(WorkspaceFileRichKind.AUDIO, WorkspaceFileRichSupport.classify("audio/note.m4a"))
        assertEquals(WorkspaceFileRichKind.VIDEO, WorkspaceFileRichSupport.classify("video/demo.mp4"))
        assertEquals(WorkspaceFileRichKind.HTML, WorkspaceFileRichSupport.classify("reports/index.html"))
        assertEquals(WorkspaceFileRichKind.MARKDOWN, WorkspaceFileRichSupport.classify("README.md"))
        assertEquals(WorkspaceFileRichKind.DELIMITED_TABLE, WorkspaceFileRichSupport.classify("data/metrics.csv"))
        assertEquals(WorkspaceFileRichKind.SOURCE_CODE, WorkspaceFileRichSupport.classify("src/Main.kt"))

        val rpcMethods = mutableListOf<String>()
        val fetchedAssetPaths = mutableListOf<String>()
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
        val pdfBytes = "%PDF-1.4\n%%EOF".toByteArray()
        val baseClient = PreviewGoatCoreClient()
        val richClient = object : si.goat.mobile.core.models.GoatCoreClient by baseClient, LiveViewHostRpc {
            override val liveViewDispatcher = dispatcher
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                rpcMethods += method
                val relPath = params.optString("relativePath")
                return when (method) {
                    "workspace_asset_url" -> CoreValueResult.Success(
                        JSONObject()
                            .put("assetUrl", JSONObject().put("relativeUrl", "/api/assets/tok-1/${relPath.substringAfterLast('/')}"))
                            .toString(),
                    )
                    else -> CoreValueResult.Success("{}")
                }
            }

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun fetchDeviceHttpBytes(
                environmentId: String?,
                path: String,
            ): CoreValueResult<Pair<ByteArray, String>> {
                fetchedAssetPaths += path
                return if (path.endsWith(".pdf")) {
                    CoreValueResult.Success(pdfBytes to "application/pdf")
                } else {
                    CoreValueResult.Success(pngBytes to "image/png")
                }
            }
        }

        val vm = FilesBrowserViewModel(
            threadId = null,
            coreClient = richClient,
            scope = backgroundScope,
            environmentId = "env-studio",
            explicitCwd = "/repo/goat",
        )
        vm.openFilePreview("assets/logo.png")
        runCurrent()
        assertTrue("Binary image must request workspace_asset_url", "workspace_asset_url" in rpcMethods)
        assertTrue("Binary image must download bytes", fetchedAssetPaths.any { it.contains("/api/assets/tok-1/logo.png") })
        val pngState = vm.uiState.value.richMediaState as? WorkspaceRichMediaState.Ready
        assertNotNull("PNG must resolve to WorkspaceRichMediaState.Ready", pngState)
        assertEquals(WorkspaceFileRichKind.IMAGE, pngState?.kind)
        assertEquals("image/png", pngState?.payload?.mimeType)

        vm.openFilePreview("docs/spec.pdf")
        runCurrent()
        val pdfState = vm.uiState.value.richMediaState as? WorkspaceRichMediaState.Ready
        assertNotNull("PDF must resolve to WorkspaceRichMediaState.Ready", pdfState)
        assertEquals(WorkspaceFileRichKind.PDF, pdfState?.kind)
        assertEquals("application/pdf", pdfState?.payload?.mimeType)
    }

    // ---- P0 S4-02: Settings > Memory V2 (Overview | History | Configure, Editor & Machine Chooser) ----

    @Test
    fun p0_s4_02_settingsMemoryV2ProvidesMachineChooserTabsEditorHistoryAndConfigure() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val goat2Env = SettingsEnvironment(
            id = "env-mac",
            label = "Mac Studio",
            kind = SettingsEnvironmentKind.GOAT2,
            memoryReachable = true,
            connected = true,
            penTarget = "env-mac",
        )
        val base = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(goat2Env),
            memory = listOf(
                SettingsMemoryItem(
                    id = "core/USER.md",
                    text = "Prefers concise replies",
                    scope = "core",
                    environmentId = "env-mac",
                    path = "core/USER.md",
                ),
            ),
        )

        // 1. Machine chooser when no environmentId is selected
        val chooserPage = SettingsPages.build(SettingsRoute.MEMORY, base, SettingsPageUi(memoryEnvironmentId = null))
        assertTrue(
            "Memory screen without selected environment must list selectable machines",
            chooserPage.sections.flatMap { it.controls }.any { it.id == SettingsMemoryV2ControlIds.SELECT_ENV_PREFIX + "env-mac" },
        )

        // 2. Overview | History | Configure tabs in pure page model
        val overviewPage = SettingsPages.build(SettingsRoute.MEMORY, base, SettingsPageUi(memoryEnvironmentId = "env-mac", memoryV2Tab = SettingsMemoryV2Tab.OVERVIEW))
        val overviewControls = overviewPage.sections.flatMap { it.controls }
        assertTrue("Overview must include tab selector", overviewControls.any { it.id == SettingsMemoryV2ControlIds.TAB_CHOICE })
        assertTrue("Overview must include search input", overviewControls.any { it.id == SettingsMemoryV2ControlIds.SEARCH_QUERY })

        val historyPage = SettingsPages.build(
            SettingsRoute.MEMORY,
            base,
            SettingsPageUi(
                memoryEnvironmentId = "env-mac",
                memoryV2Tab = SettingsMemoryV2Tab.HISTORY,
                memoryV2HistoryRuns = listOf(SettingsMemoryV2HistoryRun("run-1", "dreaming", "2026-12-21T10:00:00Z", "Mac Studio", "Consolidated 3 facts")),
            ),
        )
        assertTrue("History tab must include filter choice", historyPage.sections.flatMap { it.controls }.any { it.id == SettingsMemoryV2ControlIds.HISTORY_FILTER })
        assertTrue("History tab must render history runs", historyPage.sections.flatMap { it.controls }.any { it.id == "memory.history.run-1" })

        val configurePage = SettingsPages.build(
            SettingsRoute.MEMORY,
            base,
            SettingsPageUi(
                memoryEnvironmentId = "env-mac",
                memoryV2Tab = SettingsMemoryV2Tab.CONFIGURE,
                memoryV2Config = SettingsMemoryV2Config(memoryEnabled = true, retention = SettingsMemoryV2Retention.DAYS_90, dreamEnabled = true),
            ),
        )
        val cfgIds = configurePage.sections.flatMap { it.controls }.map { it.id }
        assertTrue(SettingsMemoryV2ControlIds.CONFIG_ENABLED in cfgIds)
        assertTrue(SettingsMemoryV2ControlIds.CONFIG_RETENTION in cfgIds)
        assertTrue(SettingsMemoryV2ControlIds.CONFIG_DREAM_ENABLED in cfgIds)

        // 3. Live RPCs: memory_read_file, memory_write_file (with baseRevision), memory_list_history_runs, memory_search
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { req ->
                when (req.method) {
                    "memory_read_file" -> true to JSONObject()
                        .put("memoryFile", JSONObject().put("path", "core/USER.md").put("content", "# User\nConcise").put("revision", "rev-42"))
                        .toString()
                    "memory_write_file" -> true to JSONObject()
                        .put("memoryEdit", JSONObject().put("revision", "rev-43"))
                        .toString()
                    "memory_list_history_runs" -> true to JSONObject()
                        .put(
                            "runs",
                            JSONArray().put(
                                JSONObject()
                                    .put("runId", "run-99")
                                    .put("kind", "edit")
                                    .put("at", "2026-12-21T12:00:00Z")
                                    .put("deviceLabel", "Mac Studio")
                                    .put("summary", "Edited core/USER.md"),
                            ),
                        )
                        .toString()
                    "memory_search" -> true to JSONObject()
                        .put("hits", JSONArray().put(JSONObject().put("path", "core/USER.md").put("line", 2).put("excerpt", "Concise")))
                        .toString()
                    else -> true to "{}"
                }
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = dispatcher)
        connectHost(bridge, "env-mac")
        val service = client.settingsSuite

        val readRes = service.readMemoryFile("env-mac", "core/USER.md") as M4CResult.Success
        assertEquals("rev-42", readRes.value.baseRevision)
        assertEquals("# User\nConcise", readRes.value.content)

        val writeRes = service.writeMemoryFile("env-mac", "core/USER.md", "# User\nVery concise", "rev-42") as M4CResult.Success
        assertEquals("rev-43", writeRes.value.second.baseRevision)
        val writeRpc = bridge.sentRpcs.last { it.method == "memory_write_file" }
        assertEquals("rev-42", JSONObject(writeRpc.paramsJson).optString("baseRevision"))

        val historyRes = service.loadMemoryHistoryRuns("env-mac", SettingsMemoryV2HistoryFilter.EDIT) as M4CResult.Success
        assertEquals(1, historyRes.value.size)
        assertEquals("run-99", historyRes.value.single().runId)

        val searchRes = service.searchMemory("env-mac", "Concise") as M4CResult.Success
        assertEquals("core/USER.md", searchRes.value.single().path)
    }

    // ---- P0 S5-03: Provider Accounts V2 (GOAT 2 hosts) + S5-02: FCM Foreground Suppression ----

    @Test
    fun p0_s5_03_providerAccountsV2DisplaysAndRefreshesGoat2EnvironmentsWithoutV1Filter() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val goat2Env = SettingsEnvironment(
            id = "env-goat2",
            label = "Jun's Mac Studio",
            kind = SettingsEnvironmentKind.GOAT2,
            connected = true,
        )
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(goat2Env),
            providers = listOf(
                SettingsProviderAccount("codex", "Codex", "2 model(s) ready", signedIn = true, environmentId = "env-goat2"),
                SettingsProviderAccount("claude", "Claude", "3 model(s) ready", signedIn = true, environmentId = "env-goat2"),
            ),
        )
        val page = SettingsPages.build(SettingsRoute.PROVIDER_ACCOUNTS, snapshot, SettingsPageUi())
        assertNull("GOAT 2 connected host must not trigger 'No connected environment'", page.emptyTitle)
        assertEquals(listOf("Jun's Mac Studio"), page.sections.map { it.title })
        val controlIds = page.sections.flatMap { it.controls }.map { it.id }
        assertTrue("Codex provider must appear on GOAT 2 host", controlIds.any { it.contains("codex") })
        assertTrue("Claude provider must appear on GOAT 2 host", controlIds.any { it.contains("claude") })
        assertTrue(
            "Provider accounts V2 must expose Refresh providers management action",
            (SettingsControlIds.PROVIDERS_REFRESH_PREFIX + "env-goat2") in controlIds,
        )

        // Verify clicking Refresh providers sends canonical refresh_providers RPC
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { true to "{}" } }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = dispatcher)
        connectHost(bridge, "env-goat2")
        client.settingsSuite.apply(SettingsMutation.Act(SettingsControlIds.PROVIDERS_REFRESH_PREFIX + "env-goat2"))
        assertTrue(
            "Refresh providers action must dispatch refresh_providers RPC",
            bridge.sentRpcs.any { it.method == "refresh_providers" },
        )
    }

    @Test
    fun p0_s5_02_fcmPushSuppressesNotificationWhenAppIsInForegroundAndPostsInBackground() {
        val fcmSource = readMainSource("core/push/GoatFcmMessagingService.kt")
        assertFalse("GoatFcmMessagingService must not hardcode foreground = { false }", fcmSource.contains("foreground = { false }"))
        assertTrue("GoatFcmMessagingService must wire ProcessLifecycleOwner foreground detection", fcmSource.contains("ProcessLifecycleOwner"))

        val ctx = RuntimeEnvironment.getApplication()
        Shadows.shadowOf(ctx).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        val nm = ctx.getSystemService(NotificationManager::class.java)!!
        val shadowNm = Shadows.shadowOf(nm)
        shadowNm.setNotificationsEnabled(true)
        PhoneAlertPreferences(ctx).enabled = true
        nm.cancelAll()

        // 1. Foreground: FCM alert MUST be suppressed
        GoatPushMessageHandler.isAppInForeground = { true }
        GoatPushMessageHandler.onPushData(
            ctx,
            mapOf(
                "kind" to "needs_you",
                "environmentId" to "env-mac-1",
                "threadId" to "thr-fg-1",
                "eventId" to "evt-fg-1",
            ),
        )
        assertEquals("FCM push must be suppressed while app is in foreground", 0, shadowNm.size())

        // 2. Background: FCM alert MUST post notification
        GoatPushMessageHandler.isAppInForeground = { false }
        GoatPushMessageHandler.onPushData(
            ctx,
            mapOf(
                "kind" to "needs_you",
                "environmentId" to "env-mac-1",
                "threadId" to "thr-bg-1",
                "eventId" to "evt-bg-1",
            ),
        )
        assertEquals("FCM push must post notification while app is in background", 1, shadowNm.size())
    }

    private fun queueItem(
        id: String,
        routedToAgent: Boolean,
        requiresBiometric: Boolean = false,
    ): InboxQueueItem = InboxQueueItem(
        id = id,
        kind = InboxQueueKind.APPROVAL,
        machineId = "env-1",
        machineLabel = "Mac Studio",
        threadTitle = "Fix build",
        title = "Run gradle test",
        environmentId = "env-1",
        requestId = "req-$id",
        threadId = "thr-1",
        routedToAgent = routedToAgent,
        canOperate = true,
        responseCapability = InboxResponseCapability.LIVE,
        requiresBiometricApproval = requiresBiometric,
    )

    private fun connectHost(bridge: FakeNativeClientBridge, envId: String) {
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = "sock-$envId",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "hello")
                .put("environmentId", envId)
                .put("hostName", "Mac Studio")
                .put("serverVersion", "2.0.0")
                .toString(),
        )
    }

    private fun readMainSource(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }
}
