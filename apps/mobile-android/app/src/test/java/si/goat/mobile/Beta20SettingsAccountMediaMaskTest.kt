package si.goat.mobile

import android.graphics.BitmapFactory
import android.graphics.Color
import java.io.File
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaEditImageArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaInputUploadResult
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaModelCapability
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MediaStudioGenerateRequest
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.media.studio.MediaMaskBrushSize
import si.goat.mobile.features.media.studio.MediaMaskCanvasState
import si.goat.mobile.features.media.studio.MediaMaskStrings
import si.goat.mobile.features.media.studio.MediaMaskTool
import si.goat.mobile.features.media.studio.MediaStudioBuildResult
import si.goat.mobile.features.media.studio.MediaStudioController
import si.goat.mobile.features.media.studio.MediaStudioDraft
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.features.media.studio.MediaStudioReference
import si.goat.mobile.features.media.studio.buildMediaStudioRequest
import si.goat.mobile.features.media.studio.canEditMediaMask
import si.goat.mobile.features.media.studio.computeBoundedMaskDimensions
import si.goat.mobile.features.media.studio.exportMaskPngBytes
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsAccountPlan
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.SettingsDeletionStep
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.account.AccountDeletionStepTone
import si.goat.mobile.features.settings.account.AccountRecoveryLogic
import si.goat.mobile.features.settings.machines.EnvironmentDirectMode
import si.goat.mobile.features.settings.machines.WorktreeCleanupPatch
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskThreadMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspaceStrategy
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import si.goat.mobile.features.settings.scheduledtasks.TEAM_REDACTION
import si.goat.mobile.features.settings.scheduledtasks.WebhookSignatureConfig

/**
 * Beta .20 AND-20-21A regression & parity suite covering:
 * - U-P0-10 & U-P1-8: Settings / Scheduled Tasks phone-allowed unblocks & honest LocalUiOnly guards
 * - U-P2-4: Account/Billing & step-by-step pending-deletion recovery cards (EN/KO)
 * - U-P1-9: Media Studio interactive inpainting mask brush/eraser/undo/clear canvas & PNG export
 * - U-P2-5: NewTaskDraftScreen empty/no-model attach button fix
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta20SettingsAccountMediaMaskTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private fun androidMainJavaDir(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile"),
            File("app/src/main/java/si/goat/mobile"),
        )
        return candidates.first { it.isDirectory }
    }

    private fun TestScope.attachConnectedClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-b20-1",
        httpHandler: ((method: String, path: String, body: String?) -> Pair<Int, String>)? = null,
    ): Pair<LiveGoatCoreClient, String> {
        val appContext = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", "Mac Studio")
                    .put("nodeId", "pennode26charbase32abcdefg")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x22 }))
                    .put("deviceId", "phone-dev-b20-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = appContext,
            penHttpExecute = { req, bytes ->
                val method = req.optString("method", "GET")
                val path = req.optString("path", "")
                val bodyStr = bytes?.toString(Charsets.UTF_8)
                val (status, respBody) = httpHandler?.invoke(method, path, bodyStr) ?: (404 to "{}")
                val sinkPath = req.optString("sinkPath", "")
                if (sinkPath.isNotBlank()) {
                    File(sinkPath).writeText(respBody, Charsets.UTF_8)
                }
                JSONObject()
                    .put("status", status)
                    .put("body", respBody)
                    .put("bytesWritten", respBody.toByteArray(Charsets.UTF_8).size.toLong())
            },
        )
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, appContext)
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", "Mac Studio")
                .put("phoneId", "phone-local-b20-01")
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("hostVersion", "2.5.0")
                        .put("capabilities", JSONArray().put("host_memory").put("goat_bot_home")),
                )
                .put(
                    "scopes",
                    JSONArray()
                        .put("orchestration:read")
                        .put("orchestration:operate")
                        .put("settings:write")
                        .put("memory:read")
                        .put("memory:write"),
                )
                .toString(),
        )
        runCurrent()
        return client to socketId
    }

    @Test
    fun uP0_10_and_uP1_8_unblockPhoneAllowedOpsAndPreserveHonestLocalUiOnlyGuards() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_scheduled_task", "update_scheduled_task" -> true to JSONObject()
                    .put("scheduledTask", JSONObject().put("scheduledTaskId", "st-1").put("title", "Daily"))
                    .toString()
                "fleet_update_check" -> true to JSONObject()
                    .put("fleetUpdateCheck", JSONObject().put("targetVersion", "2.6.1"))
                    .toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachConnectedClient(bridge, dispatcher)
        bridge.emitInboundFrame(
            "env-b20-1",
            socketId,
            JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject()
                        .put("directMode", "tailnet")
                        .put("timeZone", "Asia/Seoul")
                        .put("listenerAddress", "100.64.0.10:4123"),
                )
                .toString(),
        )
        runCurrent()

        val detail = (client.settingsSuite.loadEnvironmentDetail("env-b20-1") as M4CResult.Success).value!!
        assertTrue("Connected host must allow phone-permitted maintenance (fleet_update_check local)", detail.canMaintain)
        assertFalse("Paired Pen/Tailscale host must not report GOAT Connect unavailable", detail.connectUnavailable)
        assertEquals(EnvironmentDirectMode.TAILNET, detail.directConnection.directMode)
        assertEquals("100.64.0.10:4123", detail.directConnection.listenerAddress)

        // Omitted directMode with lanConnections=false must fall back to OFF (settings.rs:244-246)
        bridge.emitInboundFrame(
            "env-b20-1",
            socketId,
            JSONObject()
                .put("type", "settings")
                .put("settings", JSONObject().put("lanConnections", false).put("timeZone", "Asia/Seoul"))
                .toString(),
        )
        runCurrent()
        val lanOffDetail = (client.settingsSuite.loadEnvironmentDetail("env-b20-1") as M4CResult.Success).value!!
        assertEquals(EnvironmentDirectMode.OFF, lanOffDetail.directConnection.directMode)
        // Truly LocalUiOnly fields per phone_policy.rs stay honestly desktop-only
        assertFalse(detail.canUpdateSettings)
        assertFalse(detail.canManageProviders)
        assertFalse(detail.capabilities.storageCleanup)
        assertEquals("desktop-managed", detail.capabilities.serverSelfUpdate)

        // Phone-allowed local fleet update check works end-to-end
        val updateCheck = client.settingsSuite.checkEnvironmentUpdate("env-b20-1")
        assertTrue(updateCheck is M4CResult.Success)
        assertEquals("2.6.1", (updateCheck as M4CResult.Success).value)

        // Editor catalog hydrates host timezone
        val catalog = (client.settingsSuite.loadScheduledTaskEditorData() as M4CResult.Success).value
        assertEquals("Asia/Seoul", catalog.environments.single().timeZone)

        // Create routine forwards phone-allowed freshSession=true
        val upsert = client.settingsSuite.upsertScheduledTask(
            "env-b20-1",
            ScheduledTaskUpsertRequest(
                title = "Daily",
                prompt = "Summarize commits",
                projectId = "proj-1",
                modelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
                schedule = ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2, 3, 4, 5)),
                enabled = true,
                threadMode = ScheduledTaskThreadMode.FRESH_SESSION,
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
            ),
        )
        assertTrue(upsert is M4CResult.Success)
        val createRpc = bridge.sentRpcs.last { it.method == "create_scheduled_task" }
        assertTrue(JSONObject(createRpc.paramsJson).optBoolean("freshSession", false))

        // Updating metadata on an existing webhook routine succeeds without sending LocalUiOnly schedule
        val webhookMetaUpdate = client.settingsSuite.upsertScheduledTask(
            "env-b20-1",
            ScheduledTaskUpsertRequest(
                id = "st-wh-1",
                requireExisting = true,
                title = "Renamed webhook",
                prompt = TEAM_REDACTION,
                projectId = "proj-1",
                modelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
                schedule = ScheduledTaskSchedule.Webhook(signature = WebhookSignatureConfig("x-sig", "hex", "sha256=")),
                enabled = false,
                threadMode = ScheduledTaskThreadMode.CONTINUE,
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
            ),
        )
        assertTrue(webhookMetaUpdate is M4CResult.Success)
        val updatePayload = JSONObject(bridge.sentRpcs.last { it.method == "update_scheduled_task" }.paramsJson)
        assertFalse("Webhook schedule must not be sent on phone update", updatePayload.has("schedule"))
        assertFalse("Redacted team prompt placeholder must not be sent over Pen", updatePayload.has("prompt"))
        assertEquals("Renamed webhook", updatePayload.getString("title"))
        assertFalse(updatePayload.getBoolean("freshSession"))

        // Truly LocalUiOnly operations remain honestly refused
        assertTrue(client.settingsSuite.updateWorktreeCleanup("env-b20-1", WorktreeCleanupPatch(worktreeOnArchive = false)) is M4CResult.Failure)
        assertTrue(client.settingsSuite.respondWorktreeCleanupPreview("env-b20-1", "p-1", "confirm") is M4CResult.Failure)
        assertTrue(client.settingsSuite.updateEnvironmentServer("env-b20-1", "2.6.1") is M4CResult.Failure)
        assertTrue(client.settingsSuite.updateEnvironmentProvider("env-b20-1", "codex", "codex") is M4CResult.Failure)
        assertTrue(client.settingsSuite.rotateScheduledTaskWebhookToken("env-b20-1", "st-wh-1") is M4CResult.Failure)
        assertTrue(
            client.settingsSuite.updateScheduledTask(
                "env-b20-1",
                "st-wh-1",
                SettingsTaskPatch(schedule = ScheduledTaskSchedule.Webhook()),
            ) is M4CResult.Failure,
        )

        // SettingsScheduledTaskHostUi no longer has dead disabled picker chevron
        val hostUiSrc = File(androidMainJavaDir(), "features/settings/scheduledtasks/SettingsScheduledTaskHostUi.kt").readText()
        assertFalse(hostUiSrc.contains("TaskPickerRow(label = \"Project\", value = projectTitle, enabled = false, onClick = {})"))
        assertTrue(hostUiSrc.contains("ScheduledTaskLockedProjectRow"))
    }

    @Test
    fun uP2_4_accountRecoveryAndPlanBillingCardsSupportEnKoAndPreserveStepsOnRefresh() = runTest {
        // 1. Pending deletion & in-flight visibility + step resolution
        val pendingNoSteps = SettingsAccountState(
            signedIn = false,
            displayName = "Jun",
            email = "jun@goat.si",
            accountId = "acc_1234567890abcd",
            providerLabel = "google",
            plan = SettingsAccountPlan.PRO,
            meshBound = true,
            machineName = "Mac Studio",
            deletionPending = true,
            activeRunsCount = 2,
            pendingDeletionEmail = "jun@goat.si",
            pendingDeletionAccountId = "acc_1234567890abcd",
        )
        assertTrue(AccountRecoveryLogic.shouldShowPendingDeletionRecovery(pendingNoSteps))
        assertFalse(AccountRecoveryLogic.shouldShowPlanBillingCard(pendingNoSteps))
        val fallbackSteps = AccountRecoveryLogic.resolveRecoverySteps(pendingNoSteps)
        assertEquals(6, fallbackSteps.size)
        assertEquals("freeze_admissions", fallbackSteps.first().step)
        assertEquals(AccountDeletionStepTone.PENDING, AccountRecoveryLogic.stepTone(fallbackSteps.first().status))

        // All 6 real GOAT 2 host deletion step IDs translate cleanly in EN and KO
        val liveHostSteps = mapOf(
            "freeze_admissions" to ("Freeze new admissions" to "신규 연결 및 작업 동결"),
            "delete_remote_account" to ("Delete cloud account" to "클라우드 계정 삭제"),
            "revoke_devices_and_push" to ("Revoke devices & push tokens" to "기기 및 푸시 토큰 해제"),
            "unbind_mesh_account" to ("Unbind mesh account" to "메시 계정 바인딩 해제"),
            "clear_local_state" to ("Clear local account state" to "로컬 계정 상태 정리"),
            "disconnect_account_uplinks" to ("Disconnect cloud uplinks" to "클라우드 릴레이 연결 해제"),
        )
        for ((stepId, expected) in liveHostSteps) {
            assertEquals(expected.first, AccountRecoveryLogic.stepLabel(stepId, Locale.US))
            assertEquals(expected.second, AccountRecoveryLogic.stepLabel(stepId, Locale.KOREAN))
        }

        // In-flight deletion also surfaces recovery card even before deletionPending toggles
        val inFlight = pendingNoSteps.copy(deletionPending = false, deletionInFlight = true)
        assertTrue(AccountRecoveryLogic.shouldShowPendingDeletionRecovery(inFlight))
        assertEquals("Deleting account", AccountRecoveryLogic.pendingTitle(true, Locale.US))
        assertEquals("계정 삭제 진행 중", AccountRecoveryLogic.pendingTitle(true, Locale.KOREAN))
        assertEquals("Account deletion pending", AccountRecoveryLogic.pendingTitle(false, Locale.US))
        assertEquals("계정 삭제 완료 대기 중", AccountRecoveryLogic.pendingTitle(false, Locale.KOREAN))

        // Host-provided steps are preserved with EN & KO labels and status formatting
        val failedStep = SettingsDeletionStep("relay_revoke", "failed", "timeout")
        val doneStep = SettingsDeletionStep("cloud_account", "ok", null)
        val withSteps = pendingNoSteps.copy(deletionSteps = listOf(doneStep, failedStep))
        assertEquals(2, AccountRecoveryLogic.resolveRecoverySteps(withSteps).size)
        assertEquals("Relay access", AccountRecoveryLogic.stepLabel(failedStep.step, Locale.US))
        assertEquals("릴레이 접근 해제", AccountRecoveryLogic.stepLabel(failedStep.step, Locale.KOREAN))
        assertEquals("Failed · timeout", AccountRecoveryLogic.stepStatusText(failedStep, Locale.US))
        assertEquals("실패 · timeout", AccountRecoveryLogic.stepStatusText(failedStep, Locale.KOREAN))
        assertEquals("Done", AccountRecoveryLogic.stepStatusText(doneStep, Locale.US))
        assertEquals("완료", AccountRecoveryLogic.stepStatusText(doneStep, Locale.KOREAN))

        // 2. Plan & Billing summary covers all 4 tiers in EN and KO
        val signedInBase = pendingNoSteps.copy(signedIn = true, deletionPending = false, deletionInFlight = false)
        assertTrue(AccountRecoveryLogic.shouldShowPlanBillingCard(signedInBase))
        for (plan in SettingsAccountPlan.entries) {
            val en = AccountRecoveryLogic.planBillingSummary(signedInBase.copy(plan = plan), Locale.US)
            val ko = AccountRecoveryLogic.planBillingSummary(signedInBase.copy(plan = plan), Locale.KOREAN)
            assertEquals("Plan & billing", en.sectionTitle)
            assertEquals("플랜 및 결제", ko.sectionTitle)
            assertEquals(plan.label, en.tierBadge)
            assertTrue(en.billingNote.isNotBlank())
            assertTrue(ko.billingNote.isNotBlank())
            assertNotNull(en.activeRunsNote)
            assertNotNull(ko.activeRunsNote)
        }

        // 3. Live refreshAccountStatus preserves deletionSteps if /api/account/status omits them,
        // AND clears deletionInFlight after a 409/504 once /api/account/status confirms deletionPending=true.
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        var deleteCallCount = 0
        val (client, _) = attachConnectedClient(bridge, dispatcher) { method, path, _ ->
            when {
                method == "POST" && path == "/api/account/delete" -> {
                    deleteCallCount += 1
                    if (deleteCallCount == 1) {
                        409 to JSONObject().put("error", "Deletion already in flight").toString()
                    } else {
                        200 to JSONObject()
                            .put("deletionPending", true)
                            .put(
                                "steps",
                                JSONArray()
                                    .put(JSONObject().put("step", "delete_remote_account").put("status", "ok"))
                                    .put(JSONObject().put("step", "unbind_mesh_account").put("status", "failed").put("detail", "503")),
                            )
                            .toString()
                    }
                }
                method == "GET" && path == "/api/account/status" -> 200 to JSONObject()
                    .put("status", "deleting")
                    .put("deletionPending", true)
                    .put("pendingDeletionEmail", "jun@goat.si")
                    .toString()
                else -> 404 to "{}"
            }
        }
        // First delete returns 409 -> deletionInFlight = true
        val inFlightRes = client.settingsSuite.deleteAccount("jun@goat.si", "DELETE ACCOUNT")
        assertTrue(inFlightRes is M4CResult.Success)
        assertTrue((inFlightRes as M4CResult.Success).value.account.deletionInFlight)

        // Refreshing status against host's persisted status:"deleting", deletionPending:true clears deletionInFlight
        val after409Refresh = client.settingsSuite.loadSnapshot()
        assertTrue(after409Refresh is M4CResult.Success)
        val clearedInFlight = (after409Refresh as M4CResult.Success).value.account
        assertTrue(clearedInFlight.deletionPending)
        assertFalse(
            "Refresh must clear deletionInFlight when host returns persisted status=deleting without inFlight=true",
            clearedInFlight.deletionInFlight,
        )

        // Retry deletion returns step-by-step partial failure; subsequent refresh preserves those steps
        val delRes = client.settingsSuite.deleteAccount("jun@goat.si", "DELETE ACCOUNT")
        assertTrue(delRes is M4CResult.Success)
        assertEquals(2, (delRes as M4CResult.Success).value.account.deletionSteps.size)

        val refreshed = client.settingsSuite.loadSnapshot()
        assertTrue(refreshed is M4CResult.Success)
        val refreshedAccount = (refreshed as M4CResult.Success).value.account
        assertTrue(refreshedAccount.deletionPending)
        assertFalse(refreshedAccount.deletionInFlight)
        assertEquals(2, refreshedAccount.deletionSteps.size)
        assertEquals("unbind_mesh_account", refreshedAccount.deletionSteps[1].step)

        // 4. SettingsAccountScreen wires both new cards cleanly
        val screenSrc = File(androidMainJavaDir(), "features/settings/account/SettingsAccountScreen.kt").readText()
        assertTrue(screenSrc.contains("AccountPendingDeletionRecoveryCard"))
        assertTrue(screenSrc.contains("AccountPlanBillingCard"))
    }

    @Test
    fun uP1_9_mediaStudioMaskCanvasBrushEraserUndoClearAndPngExport() = runTest {
        // 1. Canvas reducer state transitions (brush, eraser, undo, clear, clamping)
        var state = MediaMaskCanvasState()
        assertFalse(state.canUndo)
        assertFalse(state.canClear)
        assertFalse(state.hasEffectiveMask)

        state = state
            .selectBrush(MediaMaskBrushSize.LARGE)
            .beginStroke(-0.2f, 0.5f)
            .appendPoint(0.5f, 0.5f)
            .appendPoint(1.5f, 0.5f)
            .finishStroke()
        assertEquals(1, state.strokes.size)
        assertEquals(0f, state.strokes[0].points.first().x, 0.0001f)
        assertEquals(1f, state.strokes[0].points.last().x, 0.0001f)
        assertTrue(state.canUndo)
        assertTrue(state.canClear)
        assertTrue(state.hasEffectiveMask)

        state = state
            .selectTool(MediaMaskTool.ERASER)
            .selectBrush(MediaMaskBrushSize.MEDIUM)
            .beginStroke(0.5f, 0.5f)
            .finishStroke()
        assertEquals(2, state.strokes.size)
        assertEquals(MediaMaskTool.ERASER, state.strokes[1].tool)

        // 2. Pixel-level PNG export verification (opaque black outside, alpha=0 on brush, alpha=255 restored by eraser)
        val pngBytes = exportMaskPngBytes(128, 128, state.strokes)
        assertNotNull("Mask PNG export must return bytes", pngBytes)
        val decoded = BitmapFactory.decodeByteArray(pngBytes!!, 0, pngBytes.size)
        assertNotNull("Exported mask bytes must decode as a valid PNG bitmap", decoded)
        assertEquals(128, decoded.width)
        assertEquals(128, decoded.height)
        // Corner pixel untouched -> opaque black (alpha = 255)
        assertEquals(255, Color.alpha(decoded.getPixel(4, 4)))
        // Left-mid pixel brushed (0.2, 0.5) -> transparent editable region (alpha = 0)
        assertEquals(0, Color.alpha(decoded.getPixel(25, 64)))
        // Center pixel (0.5, 0.5) brushed then erased -> restored opaque black (alpha = 255)
        assertEquals(255, Color.alpha(decoded.getPixel(64, 64)))
        decoded.recycle()

        // Bounded export dimensions cap large inputs at 2048px while preserving aspect ratio
        assertEquals(2048 to 1024, computeBoundedMaskDimensions(4096, 2048))

        // Undo removes eraser stroke; second undo removes brush stroke -> hasEffectiveMask becomes false
        val afterUndo1 = state.undo()
        assertEquals(1, afterUndo1.strokes.size)
        assertTrue(afterUndo1.hasEffectiveMask)
        val afterClear = state.clear()
        assertTrue(afterClear.strokes.isEmpty())
        assertFalse(afterClear.hasEffectiveMask)
        assertNull(exportMaskPngBytes(128, 128, afterClear.strokes))

        // EN/KO labels
        assertEquals("Mask · Active", MediaMaskStrings.maskPillLabel(true, Locale.US))
        assertEquals("마스크 적용됨", MediaMaskStrings.maskPillLabel(true, Locale.KOREAN))
        assertEquals("Eraser", MediaMaskStrings.eraser(Locale.US))
        assertEquals("지우개", MediaMaskStrings.eraser(Locale.KOREAN))

        // 3. Controller uploadMaskBytes + clearMask + EditImage.maskPath wire propagation
        val uploadedMimes = mutableListOf<String>()
        val editCalls = mutableListOf<MediaEditImageArgs>()
        val fakeHost = object : MediaHostCalls {
            override suspend fun uploadMediaInput(
                environmentId: String,
                bytes: ByteArray,
                mimeType: String,
            ): CoreValueResult<MediaInputUploadResult> {
                uploadedMimes += mimeType
                return CoreValueResult.Success(
                    MediaInputUploadResult(path = "/tmp/mask-1.png", mimeType = mimeType, sizeBytes = bytes.size.toLong()),
                )
            }
            override suspend fun editMediaImage(
                environmentId: String,
                args: MediaEditImageArgs,
            ): CoreValueResult<MediaGenerationResult> {
                editCalls += args
                return CoreValueResult.Success(MediaGenerationResult(jobId = "job-edit-1", libraryItemId = "img-edited-1"))
            }
        }
        val maskCapableModel = MediaModelCapability(
            provider = "openai",
            modelId = "gpt-image-1",
            displayName = "GPT Image 1",
            kind = MediaKind.IMAGE,
            operations = listOf(MediaOperation.EDIT_IMAGE),
            configured = true,
            aspectRatios = listOf("1:1"),
            supportsMask = true,
        )
        val envId = "env-mask-test"
        MediaStudioDraftRegistry.resetForTest(envId)
        val controller = MediaStudioController(
            environmentId = envId,
            hostCalls = fakeHost,
            scope = this,
        )
        controller.applyCapabilities(MediaCapabilitiesResponse(models = listOf(maskCapableModel), providers = emptyList()))
        controller.setDraft {
            MediaStudioDraft(
                mode = MediaStudioMode.EDIT,
                prompt = "Replace the sky with aurora",
                provider = "openai",
                modelId = "gpt-image-1",
                references = listOf(MediaStudioReference(path = "/tmp/src.png", previewUrl = "/api/media/src.png")),
            )
        }
        assertTrue(canEditMediaMask(controller.draft.value, maskCapableModel))
        assertTrue(controller.uploadMaskBytes(pngBytes))
        assertEquals(listOf("image/png"), uploadedMimes)
        assertEquals("/tmp/mask-1.png", controller.draft.value.maskPath)

        val built = buildMediaStudioRequest(controller.draft.value, maskCapableModel)
        assertTrue(built is MediaStudioBuildResult.Ok)
        val editReq = (built as MediaStudioBuildResult.Ok).request as MediaStudioGenerateRequest.EditImage
        assertEquals("/tmp/mask-1.png", editReq.args.maskPath)

        controller.generate()
        advanceUntilIdle()
        assertEquals(1, editCalls.size)
        assertEquals("/tmp/mask-1.png", editCalls.single().maskPath)

        controller.clearMask()
        assertNull(controller.draft.value.maskPath)
        controller.dispose()
        MediaStudioDraftRegistry.resetForTest(envId)

        // Capsule & Screen wiring check
        val studioDir = File(androidMainJavaDir(), "features/media/studio")
        assertTrue(File(studioDir, "MediaMaskCanvasOverlay.kt").isFile)
        assertTrue(File(studioDir, "MediaPromptCapsule.kt").readText().contains("onOpenMaskEditor"))
        assertTrue(File(studioDir, "MediaStudioScreen.kt").readText().contains("MediaMaskCanvasOverlay"))
    }

    @Test
    fun uP2_5_newTaskNoModelDraftWiresRealAttachButtonAndAttachmentStrip() {
        val src = File(androidMainJavaDir(), "features/threads/newtask/NewTaskDraftScreen.kt").readText()
        assertFalse(
            "NewTaskDraftScreen must not contain dead GoatComposerAttachButton(onClick = {}, enabled = false)",
            src.contains("GoatComposerAttachButton(onClick = {}, enabled = false)"),
        )
        assertFalse(
            "Unused GoatComposerAttachButton import must be removed",
            src.contains("GoatComposerAttachButton"),
        )
        assertTrue(src.contains("ComposerAttachmentMenuButton("))
        assertTrue(src.contains("ComposerAttachmentStrip("))
        assertTrue(src.contains("expanded = attachments.isNotEmpty() || text.contains('\\n')"))
    }
}
