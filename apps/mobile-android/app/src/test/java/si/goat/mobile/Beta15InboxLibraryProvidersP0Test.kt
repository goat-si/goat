package si.goat.mobile

import android.Manifest
import android.app.NotificationManager
import android.os.Build
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PhoneAlertPreferences
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot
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
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsDecisionState
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsProviderAccount
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ControlIds
import si.goat.mobile.features.settings.memory.SettingsMemoryV2FileDraft
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryRun
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Parsers
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Retention
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Tab
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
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

    // ---- P0 S3-01: Real Decision History + bad_frame latch + CutoverGated wiring ----

    @Test
    fun p0_s3_01_decisionHistorySupportsDecisionListAndLatchesBadFrameCleanlyThroughCutover() = runTest {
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
        val liveClient = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = dispatcher)
        connectHost(bridge, "env-1")

        // Verify CutoverGatedGoatCoreClient preserves autoRefreshDecisionsOnToggle = true (P0 #4b)
        val gatedClient = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = MutableStateFlow(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { liveClient },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        assertTrue(
            "CutoverGatedGoatCoreClient must forward autoRefreshDecisionsOnToggle=true",
            gatedClient.settingsSuite.autoRefreshDecisionsOnToggle,
        )

        val refreshed = gatedClient.settingsSuite.refreshDecisions(includeClosed = true)
        assertTrue(refreshed is M4CResult.Success<*>)
        val decisionRpc = bridge.sentRpcs.lastOrNull { it.method == "decision_list" }
        assertNotNull(decisionRpc)
        assertFalse("includeClosed=true must omit status filter", JSONObject(decisionRpc!!.paramsJson).has("status"))

        val snapshot = (refreshed as M4CResult.Success<SettingsSuiteSnapshot>).value
        assertEquals(SettingsDecisionState.ANSWERED, snapshot.decisions.first { it.id == "dec-closed-1" }.state)
        assertEquals("Ship it", snapshot.decisions.first { it.id == "dec-closed-1" }.answer)
        assertEquals("Jun", snapshot.decisions.first { it.id == "dec-closed-1" }.answeredBy)
        assertEquals(SettingsDecisionState.EXPIRED, snapshot.decisions.first { it.id == "dec-expired-1" }.state)

        // LiveReviewDecisionsRepository feeds real closed decisions into DecisionHistoryScreen
        val repo = LiveReviewDecisionsRepository(gatedClient)
        val page = repo.loadDecisions(DecisionHistoryQuery.of("env-1", includeClosed = true)).getOrThrow()
        assertEquals(3, page.items.size)
        assertEquals(DecisionStatus.ANSWERED, page.items.first { it.id == "dec-closed-1" }.status)

        // When a GOAT 2 host rejects decision_list with bad_frame, latch per socket and project from subscribe_inbox
        val badFrameInner = FakeNativeClientBridge()
        val badFrameBridge = object : si.goat.mobile.core.ffi.NativeClientBridge by badFrameInner {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): si.goat.mobile.core.ffi.NativeRpcOutboundFrame {
                if (method == "decision_list") {
                    val sent = FakeNativeClientBridge.SentRpc(environmentId, method, paramsJson, clientRequestId, "req-bad-${badFrameInner.sentRpcs.size + 1}", timeoutMs)
                    badFrameInner.sentRpcs.add(sent)
                    badFrameInner.emitChange(
                        NativeClientChange(
                            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                            environmentId = environmentId,
                            requestId = sent.requestId,
                            method = method,
                            ok = false,
                            errorCodeText = "bad_frame",
                            errorMessage = "unknown variant `decision_list`",
                            revision = badFrameInner.sentRpcs.size.toLong(),
                        ),
                    )
                    return si.goat.mobile.core.ffi.NativeRpcOutboundFrame(
                        environmentId = environmentId,
                        socketId = socketId,
                        attachmentEpoch = attachmentEpoch,
                        requestId = sent.requestId,
                        clientRequestId = clientRequestId,
                        subscriptionId = null,
                        payloadJson = paramsJson,
                    )
                }
                return badFrameInner.sendRpcRequest(environmentId, method, paramsJson, socketId, attachmentEpoch, clientRequestId, timeoutMs, sendViaPen, nowMs)
            }
        }
        val badFrameClient = LiveGoatCoreClient(PenChannel.DEV, badFrameBridge, ioDispatcher = dispatcher)
        connectHost(badFrameInner, "env-g2")
        badFrameInner.emitInboundFrame(
            "env-g2",
            "sock-env-g2",
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "dec-live-g2")
                            .put("source", "decision")
                            .put("title", "Confirm staging push")
                            .put("status", "open"),
                    ),
                )
                .toString(),
        )
        val badFrameRepo = LiveReviewDecisionsRepository(badFrameClient)
        val firstFallback = badFrameRepo.loadDecisions(DecisionHistoryQuery.of("env-g2", includeClosed = true)).getOrThrow()
        assertTrue("Fallback must project live subscribe_inbox decision", firstFallback.items.any { it.id == "dec-live-g2" })
        val callsAfterFirst = badFrameInner.sentRpcs.count { it.method == "decision_list" }
        assertEquals("First probe should only send decision_list once", 1, callsAfterFirst)
        badFrameRepo.loadDecisions(DecisionHistoryQuery.of("env-g2", includeClosed = true)).getOrThrow()
        assertEquals(
            "Unsupported decision_list must be latched and never spammed in repo",
            1,
            badFrameInner.sentRpcs.count { it.method == "decision_list" },
        )
        // Also verify SettingsSuiteService latches per socket after a single bad_frame
        badFrameClient.settingsSuite.refreshDecisions(includeClosed = true)
        val afterSettingsFirst = badFrameInner.sentRpcs.count { it.method == "decision_list" }
        badFrameClient.settingsSuite.refreshDecisions(includeClosed = true)
        assertEquals(
            "SettingsSuiteService must latch bad_frame per socket and never spam",
            afterSettingsFirst,
            badFrameInner.sentRpcs.count { it.method == "decision_list" },
        )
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
        assertEquals(0, inboxActionableBadgeCount(InboxQueueSnapshot(items = listOf(queueItem("a1", routedToAgent = true)))))

        val shellSource = readMainSource("navigation/WorkspaceShell.kt")
        assertFalse(shellSource.contains("it.items.size") || shellSource.contains("inboxQueue.value.items.size"))
        assertTrue(shellSource.contains("inboxActionableBadgeCount"))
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
        val vm = InboxQueueViewModel(client = fakeClient, scope = backgroundScope, biometricAuthorizer = countingUnavailable)

        assertFalse(routineItem.requiresBiometricPolicy())
        assertTrue(vm.approve(routineItem, "accept", grouped = false))
        runCurrent()
        assertEquals("Routine approval must NOT invoke BiometricPrompt", 0, promptCount)
        assertEquals(1, dispatched.size)
        assertNull(vm.actions.value.errors[routineItem.id])

        val vmFailClosed = InboxQueueViewModel(
            client = fakeClient,
            scope = backgroundScope,
            biometricAuthorizer = FailClosedInboxBiometricAuthorizer(),
        )
        assertTrue(vmFailClosed.approve(routineItem, "acceptForSession", grouped = false))
        runCurrent()
        assertEquals(2, dispatched.size)

        assertTrue(sensitiveItem.requiresBiometricPolicy())
        assertTrue(vm.approve(sensitiveItem, "accept", grouped = false))
        runCurrent()
        assertEquals("Sensitive policy approval MUST invoke BiometricPrompt", 1, promptCount)
        assertEquals("Unavailable biometric must block sensitive approval", 2, dispatched.size)
        assertNotNull(vm.actions.value.errors[sensitiveItem.id])
    }

    // ---- P0 S4-01: Workspace File Viewer Binary/Rich File Support + Security + Unknown Text Extensions ----

    @Test
    fun p0_s4_01_workspaceFileViewerRichBinarySupportUnknownTextExtensionsAndStrictUrlValidation() = runTest(UnconfinedTestDispatcher()) {
        // Known rich/binary kinds
        assertEquals(WorkspaceFileRichKind.IMAGE, WorkspaceFileRichSupport.classify("shots/demo.png"))
        assertEquals(WorkspaceFileRichKind.SVG, WorkspaceFileRichSupport.classify("icons/logo.svg"))
        assertEquals(WorkspaceFileRichKind.PDF, WorkspaceFileRichSupport.classify("docs/spec.pdf"))
        assertEquals(WorkspaceFileRichKind.AUDIO, WorkspaceFileRichSupport.classify("audio/note.m4a"))
        assertEquals(WorkspaceFileRichKind.VIDEO, WorkspaceFileRichSupport.classify("video/demo.mp4"))
        assertEquals(WorkspaceFileRichKind.HTML, WorkspaceFileRichSupport.classify("reports/index.html"))
        assertEquals(WorkspaceFileRichKind.MARKDOWN, WorkspaceFileRichSupport.classify("README.md"))
        assertEquals(WorkspaceFileRichKind.DELIMITED_TABLE, WorkspaceFileRichSupport.classify("data/metrics.csv"))

        // P0 #5: Unrecognized source/config extensions MUST stay SOURCE_CODE (never EXTERNAL_BINARY)
        for (sourcePath in listOf("api/schema.proto", "infra/main.tf", "infra/vars.hcl", "flake.nix", "src/main.zig", "proguard-rules.pro", "Info.plist", "BUILD", "CODEOWNERS")) {
            assertEquals("$sourcePath must classify as SOURCE_CODE", WorkspaceFileRichKind.SOURCE_CODE, WorkspaceFileRichSupport.classify(sourcePath))
            assertFalse("$sourcePath must not trigger binary fetch", WorkspaceFileRichSupport.requiresBinaryAssetFetch(WorkspaceFileRichSupport.classify(sourcePath)))
        }

        // P1 #6: Strict asset URL validation via LiveGoatRichContentHost.isAllowedRichAssetPath
        assertNull(
            "Must reject arbitrary host API path /api/account/status",
            WorkspaceFileRichSupport.extractRelativeAssetUrl(JSONObject().put("assetUrl", JSONObject().put("relativeUrl", "/api/account/status")).toString()),
        )
        assertNull(
            "Must reject whitespace/control characters in asset URL",
            WorkspaceFileRichSupport.extractRelativeAssetUrl(JSONObject().put("assetUrl", JSONObject().put("relativeUrl", "/api/assets/tok/a b.png")).toString()),
        )
        assertEquals(
            "Must allow valid filename containing double dots",
            "/api/assets/tok-1/report..v2.png",
            WorkspaceFileRichSupport.extractRelativeAssetUrl(JSONObject().put("assetUrl", JSONObject().put("relativeUrl", "/api/assets/tok-1/report..v2.png")).toString()),
        )

        val rpcMethods = mutableListOf<String>()
        val fetchedAssetPaths = mutableListOf<String>()
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
        val pdfBytes = "%PDF-1.4\n%%EOF".toByteArray()
        val baseClient = PreviewGoatCoreClient()
        val richClient = object : si.goat.mobile.core.models.GoatCoreClient by baseClient, LiveViewHostRpc {
            override val liveViewDispatcher = UnconfinedTestDispatcher(testScheduler)
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                rpcMethods += method
                val relPath = params.optString("relativePath")
                return when (method) {
                    "workspace_list_entries" -> CoreValueResult.Success(
                        JSONObject().put(
                            "workspaceListing",
                            JSONObject().put(
                                "entries",
                                JSONArray().put(
                                    JSONObject()
                                        .put("path", "video/huge.mp4")
                                        .put("name", "huge.mp4")
                                        .put("kind", "file")
                                        .put("sizeBytes", 50L * 1024L * 1024L),
                                ),
                            ),
                        ).toString(),
                    )
                    "workspace_asset_url" -> CoreValueResult.Success(
                        JSONObject()
                            .put("assetUrl", JSONObject().put("relativeUrl", "/api/assets/tok-1/${relPath.substringAfterLast('/')}"))
                            .toString(),
                    )
                    "workspace_read_file" -> CoreValueResult.Success(
                        JSONObject()
                            .put("workspaceFile", JSONObject().put("relativePath", relPath).put("contents", "syntax = \"proto3\";"))
                            .toString(),
                    )
                    else -> CoreValueResult.Success("{}")
                }
            }

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> {
                fetchedAssetPaths += path
                return if (path.endsWith(".pdf")) CoreValueResult.Success(pdfBytes to "application/pdf")
                else CoreValueResult.Success(pngBytes to "image/png")
            }
        }

        val vm = FilesBrowserViewModel(
            threadId = null,
            coreClient = richClient,
            scope = backgroundScope,
            environmentId = "env-studio",
            explicitCwd = "/repo/goat",
        )
        vm.load()
        runCurrent()

        // PNG -> workspace_asset_url + download
        vm.openFilePreview("assets/logo.png")
        runCurrent()
        assertTrue("workspace_asset_url" in rpcMethods)
        assertTrue(fetchedAssetPaths.any { it.contains("/api/assets/tok-1/logo.png") })
        val pngState = vm.uiState.value.richMediaState as? WorkspaceRichMediaState.Ready
        assertEquals(WorkspaceFileRichKind.IMAGE, pngState?.kind)

        // PDF -> workspace_asset_url + download
        vm.openFilePreview("docs/spec.pdf")
        runCurrent()
        val pdfState = vm.uiState.value.richMediaState as? WorkspaceRichMediaState.Ready
        assertEquals(WorkspaceFileRichKind.PDF, pdfState?.kind)

        // Unknown text extension (.proto) -> workspace_read_file (NOT workspace_asset_url!)
        rpcMethods.clear()
        vm.openFilePreview("api/schema.proto")
        runCurrent()
        assertTrue("workspace_read_file" in rpcMethods)
        assertFalse("workspace_asset_url" in rpcMethods)

        // Oversized 50MB video -> rejected cleanly before downloading into heap ByteArray
        fetchedAssetPaths.clear()
        vm.openFilePreview("video/huge.mp4")
        runCurrent()
        assertTrue("Oversized 50MB video must not be downloaded into heap ByteArray", fetchedAssetPaths.isEmpty())
        assertTrue(vm.uiState.value.richMediaState is WorkspaceRichMediaState.Failed)
    }

    // ---- P0 S4-02: Settings > Memory V2 (Canonical Rust Wire, Hydration, Secondary Machine, Race Guards) ----

    @Test
    fun p0_s4_02_settingsMemoryV2CanonicalWireHydrationSecondaryMachineAndRaceGuards() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)

        // 1. Canonical Rust `memoryHistoryRuns` array & `deviceId`/`actor` parsing (P0 #2)
        val canonicalHistoryJson = JSONObject()
            .put(
                "memoryHistoryRuns",
                JSONArray().put(
                    JSONObject()
                        .put("runId", "run-canon-1")
                        .put("kind", "dreaming")
                        .put("at", "2026-12-21T12:00:00Z")
                        .put("actor", "dreaming")
                        .put("deviceId", "mac-studio-dev")
                        .put("summary", "Consolidated 4 episodic facts")
                        .put("revertible", true),
                ),
            )
            .toString()
        val parsedRuns = SettingsMemoryV2Parsers.parseHistoryRuns(canonicalHistoryJson)
        assertEquals("Canonical top-level memoryHistoryRuns JSONArray must parse", 1, parsedRuns.size)
        assertEquals("run-canon-1", parsedRuns.single().runId)
        assertEquals("mac-studio-dev", parsedRuns.single().deviceLabel)
        assertTrue(parsedRuns.single().revertible)

        // 2. Flat top-level camelCase `update_settings` wire contract (P0 #1) + Hydration from hostSettings (P0 #3)
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { req ->
                when (req.method) {
                    "memory_list_files" -> true to JSONObject()
                        .put(
                            "memoryFiles",
                            JSONArray().put(JSONObject().put("path", "core/USER.md").put("title", "User profile").put("kind", "core")),
                        )
                        .toString()
                    "memory_read_file" -> true to JSONObject()
                        .put("memoryFile", JSONObject().put("path", "core/USER.md").put("content", "# User\nConcise").put("revision", "rev-42"))
                        .toString()
                    "memory_write_file" -> true to JSONObject()
                        .put("memoryEdit", JSONObject().put("revision", "rev-43"))
                        .toString()
                    "memory_list_history_runs" -> true to canonicalHistoryJson
                    "memory_search" -> true to JSONObject()
                        .put("memorySearch", JSONObject().put("hits", JSONArray().put(JSONObject().put("path", "core/USER.md").put("line", 2).put("excerpt", "Concise"))))
                        .toString()
                    else -> true to "{}"
                }
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = dispatcher)
        connectHost(bridge, "env-mac-1")
        connectHost(bridge, "env-mac-2")
        // Hydrate host settings (`type: "settings"`) for env-mac-1 with real retention=30d and dreamEnabled=true
        bridge.emitInboundFrame(
            "env-mac-1",
            "sock-env-mac-1",
            JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject()
                        .put("memoryEnabled", true)
                        .put("memoryEpisodicRetention", "30d")
                        .put("memoryDreamEnabled", true)
                        .put("memoryDreamRequireL1Approval", false),
                )
                .toString(),
        )

        val service = client.settingsSuite
        val loaded = service.loadSnapshot() as M4CResult.Success
        val hydratedCfg = loaded.value.memoryConfigByEnvironment["env-mac-1"]
        assertNotNull("Host settings must hydrate memoryConfigByEnvironment", hydratedCfg)
        assertEquals(SettingsMemoryV2Retention.DAYS_30, hydratedCfg?.retention)
        assertEquals(true, hydratedCfg?.dreamEnabled)
        assertEquals(false, hydratedCfg?.dreamRequireL1Approval)

        // Single-field patch sends flat top-level `memoryDreamEnabled` (NO nested `memory`, NO `machine`)
        val patchRes = service.updateMemoryConfig("env-mac-1", SettingsMemoryV2ConfigPatch(dreamEnabled = false))
        assertTrue(patchRes is M4CResult.Success)
        val updateRpc = bridge.sentRpcs.last { it.method == "update_settings" }
        val updateJson = JSONObject(updateRpc.paramsJson)
        assertFalse("Must NOT send invalid nested 'memory' object", updateJson.has("memory"))
        assertFalse("Must NOT send 'machine' on phone-allowed update_settings", updateJson.has("machine"))
        assertEquals(false, updateJson.getBoolean("memoryDreamEnabled"))
        assertFalse("Single-field patch must not clobber unrelated retention field", updateJson.has("memoryEpisodicRetention"))

        // Secondary machine memory files load on machine switch (P1 #7)
        val env2Loaded = service.loadMemoryFiles("env-mac-2") as M4CResult.Success
        assertTrue(
            "Secondary machine switch must fetch and populate its memory files",
            env2Loaded.value.memory.any { it.environmentId == "env-mac-2" && it.path == "core/USER.md" },
        )

        // Read/Write/Search/History RPCs
        val readRes = service.readMemoryFile("env-mac-1", "core/USER.md") as M4CResult.Success
        assertEquals("rev-42", readRes.value.baseRevision)
        val writeRes = service.writeMemoryFile("env-mac-1", "core/USER.md", "# User\nUpdated", "rev-42") as M4CResult.Success
        assertEquals("rev-43", writeRes.value.second.baseRevision)
        val historyRes = service.loadMemoryHistoryRuns("env-mac-1", SettingsMemoryV2HistoryFilter.DREAMING) as M4CResult.Success
        assertEquals("run-canon-1", historyRes.value.single().runId)
        val searchRes = service.searchMemory("env-mac-1", "Concise") as M4CResult.Success
        assertEquals("core/USER.md", searchRes.value.single().path)

        // P0 #3 + P1 #8: Optimistic config rollback on failure + closed editor never resurrected on save failure
        val writeGate = CompletableDeferred<M4CResult<Pair<SettingsSuiteSnapshot, SettingsMemoryV2FileDraft>>>()
        val baseSnap = SettingsSuiteFixtures.snapshot().copy(
            memoryConfigByEnvironment = mapOf("env-studio" to SettingsMemoryV2Config(dreamEnabled = false, retention = SettingsMemoryV2Retention.DAYS_90)),
        )
        val failingService = object : SettingsSuiteService by PreviewSettingsSuiteService(baseSnap) {
            override suspend fun writeMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?) = writeGate.await()
            override suspend fun updateMemoryConfig(environmentId: String, patch: SettingsMemoryV2ConfigPatch): M4CResult<SettingsSuiteSnapshot> =
                M4CResult.Failure(M4CServiceError.ValidationFailed("Rejected by host"))
        }
        val vm = SettingsSuiteViewModel(failingService)
        vm.load()
        advanceUntilIdle()
        vm.updateMemoryV2Config("env-studio", SettingsMemoryV2ConfigPatch(dreamEnabled = true))
        advanceUntilIdle()
        assertEquals(
            "Failed updateMemoryV2Config must roll back optimistic toggle to host value",
            false,
            vm.uiState.value.effectiveMemoryV2Config("env-studio").dreamEnabled,
        )

        vm.openMemoryV2Editor("env-studio", "USER.md")
        advanceUntilIdle()
        assertNotNull(vm.uiState.value.memoryV2Editor)
        vm.updateMemoryV2DraftContent("edited text")
        vm.saveMemoryV2Draft()
        vm.closeMemoryV2Editor()
        assertNull(vm.uiState.value.memoryV2Editor)
        writeGate.complete(M4CResult.Failure(M4CServiceError.ValidationFailed("Conflict")))
        advanceUntilIdle()
        assertNull("Closed editor must NEVER be resurrected by late save failure", vm.uiState.value.memoryV2Editor)

        // Machine chooser & Overview/History/Configure page models
        val goat2Env = SettingsEnvironment("env-mac", "Mac Studio", SettingsEnvironmentKind.GOAT2, memoryReachable = true, connected = true, penTarget = "env-mac")
        val modelSnap = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(goat2Env),
            memory = listOf(SettingsMemoryItem("core/USER.md", "Prefers concise replies", "core", environmentId = "env-mac", path = "core/USER.md")),
        )
        val chooserPage = SettingsPages.build(SettingsRoute.MEMORY, modelSnap, SettingsPageUi(memoryEnvironmentId = null))
        assertTrue(chooserPage.sections.flatMap { it.controls }.any { it.id == SettingsMemoryV2ControlIds.SELECT_ENV_PREFIX + "env-mac" })
        val overviewPage = SettingsPages.build(SettingsRoute.MEMORY, modelSnap, SettingsPageUi(memoryEnvironmentId = "env-mac", memoryV2Tab = SettingsMemoryV2Tab.OVERVIEW))
        assertTrue(overviewPage.sections.flatMap { it.controls }.any { it.id == SettingsMemoryV2ControlIds.TAB_CHOICE })
        val historyPage = SettingsPages.build(
            SettingsRoute.MEMORY,
            modelSnap,
            SettingsPageUi(
                memoryEnvironmentId = "env-mac",
                memoryV2Tab = SettingsMemoryV2Tab.HISTORY,
                memoryV2HistoryRuns = listOf(SettingsMemoryV2HistoryRun("run-1", "dreaming", "2026-12-21T10:00:00Z", "Mac Studio", "Consolidated 3 facts")),
            ),
        )
        assertTrue(historyPage.sections.flatMap { it.controls }.any { it.id == "memory.history.run-1" })
    }

    // ---- P0 S5-03: Provider Accounts V2 (GOAT 2 + Error Propagation) + S5-02: FCM Foreground Suppression ----

    @Test
    fun p0_s5_03_providerAccountsV2SupportsGoat2HostsAndPropagatesRefreshErrors() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val goat2Env = SettingsEnvironment("env-goat2", "Jun's Mac Studio", SettingsEnvironmentKind.GOAT2, connected = true)
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(goat2Env),
            providers = listOf(
                SettingsProviderAccount("codex", "Codex", "2 model(s) ready", signedIn = true, environmentId = "env-goat2"),
                SettingsProviderAccount("claude", "Claude", "3 model(s) ready", signedIn = true, environmentId = "env-goat2"),
            ),
        )
        val page = SettingsPages.build(SettingsRoute.PROVIDER_ACCOUNTS, snapshot, SettingsPageUi())
        assertNull(page.emptyTitle)
        assertEquals(listOf("Jun's Mac Studio"), page.sections.map { it.title })
        val controlIds = page.sections.flatMap { it.controls }.map { it.id }
        assertTrue(controlIds.any { it.contains("codex") })
        assertTrue(controlIds.any { it.contains("claude") })
        assertTrue((SettingsControlIds.PROVIDERS_REFRESH_PREFIX + "env-goat2") in controlIds)

        // Empty GOAT 2 host still exposes Refresh providers action
        val emptyGoat2Page = SettingsPages.build(SettingsRoute.PROVIDER_ACCOUNTS, snapshot.copy(providers = emptyList()), SettingsPageUi())
        assertTrue(emptyGoat2Page.sections.flatMap { it.controls }.any { it.id == SettingsControlIds.PROVIDERS_REFRESH_PREFIX + "env-goat2" })

        // P1 #9: Refresh providers RPC failure MUST propagate as M4CResult.Failure (not swallowed!)
        val failingBridge = FakeNativeClientBridge().apply {
            rpcResponder = { req ->
                if (req.method == "refresh_providers") false to "local_ui_only: refresh_providers denied on relayed machine"
                else true to "{}"
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, failingBridge, ioDispatcher = dispatcher)
        connectHost(failingBridge, "env-goat2")
        val failedRefresh = client.settingsSuite.apply(SettingsMutation.Act(SettingsControlIds.PROVIDERS_REFRESH_PREFIX + "env-goat2"))
        assertTrue("Failed refresh_providers RPC must return M4CResult.Failure", failedRefresh is M4CResult.Failure)
    }

    @Test
    fun p0_s5_02_fcmPushSuppressesNotificationWhenAppIsInForegroundAndPostsInBackground() {
        val fcmSource = readMainSource("core/push/GoatFcmMessagingService.kt")
        assertFalse(fcmSource.contains("foreground = { false }"))
        assertTrue(fcmSource.contains("ProcessLifecycleOwner"))

        val ctx = RuntimeEnvironment.getApplication()
        Shadows.shadowOf(ctx).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        val nm = ctx.getSystemService(NotificationManager::class.java)!!
        val shadowNm = Shadows.shadowOf(nm)
        shadowNm.setNotificationsEnabled(true)
        PhoneAlertPreferences(ctx).enabled = true
        nm.cancelAll()

        GoatPushMessageHandler.isAppInForeground = { true }
        GoatPushMessageHandler.onPushData(
            ctx,
            mapOf("kind" to "needs_you", "environmentId" to "env-mac-1", "threadId" to "thr-fg-1", "eventId" to "evt-fg-1"),
        )
        assertEquals("FCM push must be suppressed while app is in foreground", 0, shadowNm.size())

        GoatPushMessageHandler.isAppInForeground = { false }
        GoatPushMessageHandler.onPushData(
            ctx,
            mapOf("kind" to "needs_you", "environmentId" to "env-mac-1", "threadId" to "thr-bg-1", "eventId" to "evt-bg-1"),
        )
        assertEquals("FCM push must post notification while app is in background", 1, shadowNm.size())
    }

    private fun queueItem(id: String, routedToAgent: Boolean, requiresBiometric: Boolean = false): InboxQueueItem = InboxQueueItem(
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
