package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.openQuestions
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first regression suite for Android Beta .18 P0 model-switch & unconfirmed resend fix:
 * 1. Same-provider model switch preserves exact `providerInstanceId` (never `"default"`).
 * 2. Stale `optionSelections` stripped/mapped against target model's `optionDescriptors`.
 * 3. `checkpoint.fold.heldInputs` + `openRequests(kind=="resend")` + runless open requests hydrated.
 * 4. Optimistic / post-switch model selection does NOT snap back on stale `card_changed` / `read_page`.
 * 5. Remote `goat2-remote:<nodeId>:<rawThreadId>` uses remote machine's catalog & routes `machine`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta18ModelSwitchResendTest {

    @After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun attachClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        clientBridge: NativeClientBridge = bridge,
    ): Pair<LiveGoatCoreClient, String> {
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_ENV,
                    label = HUB_NAME,
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = "a".repeat(43),
                    deviceId = "dev-$HUB_ENV",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = clientBridge,
            secretStore = store,
            ioDispatcher = dispatcher,
        )
        val socketId = bridge.openedManagedSockets.lastOrNull { it.first == HUB_ENV }?.second?.socketId
            ?: "pen-$HUB_ENV-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", HUB_ENV)
                .put("label", HUB_NAME)
                .toString(),
        )
        return client to socketId
    }

    @Test
    fun mode1_sameProviderSwitchWithMultiAccountCatalogAndMissingExplicitPreservesExactInstanceId() {
        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_000L }
        catalog.handleProvidersFrame(
            HUB_ENV,
            JSONObject().put(
                "providers",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("instanceId", "claude-work")
                            .put("driver", "claude")
                            .put("displayName", "Claude Work")
                            .put(
                                "models",
                                JSONArray()
                                    .put(JSONObject().put("slug", "claude-opus-4-6").put("name", "Claude Opus 4.6"))
                                    .put(JSONObject().put("slug", "claude-sonnet-4-6").put("name", "Claude Sonnet 4.6")),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("instanceId", "claude-personal")
                            .put("driver", "claude")
                            .put("displayName", "Claude Personal")
                            .put(
                                "models",
                                JSONArray()
                                    .put(JSONObject().put("slug", "claude-opus-4-6").put("name", "Claude Opus 4.6"))
                                    .put(JSONObject().put("slug", "claude-sonnet-4-6").put("name", "Claude Sonnet 4.6")),
                            ),
                    ),
            ),
        )
        val current = ComposerSelection(
            modelId = "claude-opus-4-6",
            modelLabel = "Claude Opus 4.6",
            providerInstanceId = "claude-work",
        )
        // Even if selection leaked "default" or null providerInstanceId, same-provider switch must keep "claude-work".
        val paramsFromNull = catalog.buildChangeThreadParams(
            environmentId = HUB_ENV,
            rawThreadId = "thr_1",
            selection = ComposerSelection(modelId = "claude-sonnet-4-6", providerInstanceId = null),
            current = current,
        )
        assertNotNull("Multi-account same-provider switch with null providerInstanceId must resolve", paramsFromNull)
        assertEquals(
            "claude-work",
            paramsFromNull!!.getJSONObject("modelSelection").getString("instanceId"),
        )

        val paramsFromDefault = catalog.buildChangeThreadParams(
            environmentId = HUB_ENV,
            rawThreadId = "thr_1",
            selection = ComposerSelection(modelId = "claude-sonnet-4-6", providerInstanceId = "default"),
            current = current,
        )
        assertNotNull("Leaked 'default' providerInstanceId must resolve to thread's real instanceId", paramsFromDefault)
        val resolvedInst = paramsFromDefault!!.getJSONObject("modelSelection").getString("instanceId")
        assertNotEquals("default", resolvedInst)
        assertEquals("claude-work", resolvedInst)
    }

    @Test
    fun mode2_optionSelectionsSanitizedAgainstTargetOptionDescriptorsAndClearedForNonReasoningModels() {
        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_000L }
        catalog.handleProvidersFrame(
            HUB_ENV,
            JSONObject().put(
                "providers",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("driver", "codex")
                            .put("displayName", "Codex")
                            .put(
                                "probe",
                                JSONObject().put(
                                    "models",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("slug", "gpt-5.4")
                                            .put("name", "GPT-5.4")
                                            .put(
                                                "capabilities",
                                                JSONObject().put(
                                                    "optionDescriptors",
                                                    JSONArray().put(
                                                        JSONObject()
                                                            .put("id", "reasoningEffort")
                                                            .put("role", "reasoning")
                                                            .put("type", "select")
                                                            .put(
                                                                "options",
                                                                JSONArray()
                                                                    .put(JSONObject().put("id", "high").put("label", "High"))
                                                                    .put(JSONObject().put("id", "xhigh").put("label", "Extra High")),
                                                            ),
                                                    ),
                                                ),
                                            ),
                                    ),
                                ),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("instanceId", "antigravity")
                            .put("driver", "antigravity")
                            .put("displayName", "Antigravity")
                            .put(
                                "probe",
                                JSONObject().put(
                                    "models",
                                    JSONArray()
                                        .put(
                                            JSONObject()
                                                .put("slug", "gemini-4-neon")
                                                .put("name", "Gemini 4 Neon")
                                                .put(
                                                    "capabilities",
                                                    JSONObject().put(
                                                        "optionDescriptors",
                                                        JSONArray().put(
                                                            JSONObject()
                                                                .put("id", "thought_level")
                                                                .put("role", "reasoning")
                                                                .put("type", "select")
                                                                .put(
                                                                    "options",
                                                                    JSONArray()
                                                                        .put(JSONObject().put("id", "medium").put("label", "Medium"))
                                                                        .put(JSONObject().put("id", "high").put("label", "High")),
                                                                ),
                                                        ),
                                                    ),
                                                ),
                                        )
                                        .put(
                                            JSONObject()
                                                .put("slug", "gemini-fast-no-reasoning")
                                                .put("name", "Gemini Fast")
                                                .put(
                                                    "capabilities",
                                                    JSONObject().put("optionDescriptors", JSONArray()),
                                                ),
                                        ),
                                ),
                            ),
                    ),
            ),
        )

        val currentCodex = ComposerSelection(
            modelId = "gpt-5.4",
            modelLabel = "GPT-5.4",
            effort = "Extra High",
            providerInstanceId = "codex",
        )

        // Switching to Antigravity with High must use option id "thought_level", NEVER "reasoningEffort".
        val toNeonHigh = catalog.buildChangeThreadParams(
            environmentId = HUB_ENV,
            rawThreadId = "thr_2",
            selection = ComposerSelection(
                modelId = "gemini-4-neon",
                effort = "High",
                providerInstanceId = "antigravity",
            ),
            current = currentCodex,
        )
        assertNotNull(toNeonHigh)
        val neonOpts = toNeonHigh!!.getJSONObject("modelSelection").optJSONArray("options")
        assertNotNull("Antigravity thought_level option should be sent", neonOpts)
        assertEquals(1, neonOpts!!.length())
        assertEquals("thought_level", neonOpts.getJSONObject(0).getString("id"))
        assertEquals("high", neonOpts.getJSONObject(0).getString("value"))

        // Switching to Antigravity with unsupported Codex effort "xhigh" must NOT send unsupported option.
        val toNeonUnsupported = catalog.buildChangeThreadParams(
            environmentId = HUB_ENV,
            rawThreadId = "thr_2",
            selection = ComposerSelection(
                modelId = "gemini-4-neon",
                effort = "xhigh",
                providerInstanceId = "antigravity",
            ),
            current = currentCodex,
        )
        assertNotNull(toNeonUnsupported)
        val unsupportedOpts = toNeonUnsupported!!.getJSONObject("modelSelection").optJSONArray("options")
        assertTrue(
            "Unsupported xhigh effort must be dropped instead of sending invalid wire option",
            unsupportedOpts == null || unsupportedOpts.length() == 0,
        )

        // Switching to a non-reasoning model must strip reasoning options AND ModelPickerState must clear effort.
        val toNoReasoning = catalog.buildChangeThreadParams(
            environmentId = HUB_ENV,
            rawThreadId = "thr_2",
            selection = ComposerSelection(
                modelId = "gemini-fast-no-reasoning",
                effort = "High",
                providerInstanceId = "antigravity",
            ),
            current = currentCodex,
        )
        assertNotNull(toNoReasoning)
        val noReasoningOpts = toNoReasoning!!.getJSONObject("modelSelection").optJSONArray("options")
        assertTrue(
            "Model with empty optionDescriptors must emit zero options",
            noReasoningOpts == null || noReasoningOpts.length() == 0,
        )

        val noReasoningOption = ComposerModelOption(
            id = "gemini-fast-no-reasoning",
            label = "Gemini Fast",
            provider = "Antigravity",
            efforts = emptyList(),
            modes = listOf("Code"),
            providerInstanceId = "antigravity",
        )
        val picked = ModelPickerState.open(currentCodex).chooseModel(noReasoningOption)
        assertEquals("Picker must clear effort when target model has no efforts", "", picked.draft.effort)
    }

    @Test
    fun mode3_checkpointFoldOpenRunlessApprovalIsHydratedFromReadPage() {
        val pageJson = JSONObject().put(
            "lines",
            JSONArray().put(
                JSONObject()
                    .put("seq", 10L)
                    .put("type", "checkpoint")
                    .put(
                        "fold",
                        JSONObject()
                            .put("heldInputs", JSONArray())
                            .put(
                                "openRequests",
                                JSONArray().put(
                                    JSONObject()
                                        .put("requestId", "req-runless-appr-1")
                                        .put("kind", "approval")
                                        .put("summary", "Approve tool call"),
                                ),
                            ),
                    ),
            ),
        ).toString()

        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val snap = ThreadDetailSnapshot(
            threadId = "thr_3",
            title = "Test",
            environmentName = HUB_NAME,
            modelLabel = "",
            isStreaming = false,
            items = parsed.items,
            pendingApprovals = parsed.foldApprovals,
            pendingUserInputs = parsed.foldUserInputs,
            pendingResends = parsed.pendingResends,
        )
        assertTrue(
            "Checkpoint open runless approval must be hydrated so user can resolve switch blocker",
            snap.openApprovals().any { it.requestId == "req-runless-appr-1" },
        )
    }

    @Test
    fun mode3b_checkpointHeldInputsAndLiveResendLifecycleUnblockProviderSwitchAndClearBanner() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var resendResolved = false
        val rejectingBridge = object : NativeClientBridge by bridge {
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
            ): NativeRpcOutboundFrame {
                if (method == LiveGoatCoreClient.METHOD_CHANGE_THREAD && !resendResolved) {
                    val reqId = "req-reject-${bridge.sentRpcs.size + 1}"
                    bridge.sentRpcs.add(FakeNativeClientBridge.SentRpc(environmentId, method, paramsJson, clientRequestId, reqId, timeoutMs))
                    bridge.emitChange(
                        NativeClientChange(
                            revision = 99L,
                            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                            environmentId = environmentId,
                            requestId = reqId,
                            method = method,
                            ok = false,
                            errorCodeText = "invalid_request",
                            errorMessage = "Resend or drop the unconfirmed message before switching providers.",
                        ),
                    )
                    return NativeRpcOutboundFrame(
                        environmentId = environmentId,
                        socketId = socketId,
                        attachmentEpoch = attachmentEpoch,
                        requestId = reqId,
                        clientRequestId = clientRequestId,
                        subscriptionId = null,
                        payloadJson = paramsJson,
                    )
                }
                return bridge.sendRpcRequest(
                    environmentId, method, paramsJson, socketId, attachmentEpoch, clientRequestId, timeoutMs, sendViaPen, nowMs,
                )
            }
        }
        val (client, socketId) = attachClient(bridge, dispatcher, rejectingBridge)
        runCurrent()

        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put(
                    "providers",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("instanceId", "claude")
                                .put("driver", "claude")
                                .put("displayName", "Claude")
                                .put("models", JSONArray().put(JSONObject().put("slug", "claude-opus-4-6").put("name", "Claude Opus 4.6"))),
                        )
                        .put(
                            JSONObject()
                                .put("instanceId", "codex")
                                .put("driver", "codex")
                                .put("displayName", "Codex")
                                .put("models", JSONArray().put(JSONObject().put("slug", "gpt-5.4").put("name", "GPT-5.4"))),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr_resend")
                        .put("title", "Blocked thread")
                        .put("appliedSeq", 5L)
                        .put(
                            "engine",
                            JSONObject()
                                .put("providerInstanceId", "claude")
                                .put("modelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4-6")),
                        ),
                )
                .toString(),
        )

        val resolvePayloads = ArrayList<JSONObject>()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                LiveGoatCoreClient.METHOD_READ_PAGE -> true to JSONObject()
                    .put(
                        "lines",
                        JSONArray().put(
                            JSONObject()
                                .put("seq", 5L)
                                .put("type", "checkpoint")
                                .put(
                                    "fold",
                                    JSONObject()
                                        .put(
                                            "heldInputs",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("requestId", "resend:run-9")
                                                    .put("runId", "run-9")
                                                    .put(
                                                        "inputs",
                                                        JSONArray().put(
                                                            JSONObject()
                                                                .put("inputId", "in-9")
                                                                .put("text", "Please refactor the model switch")
                                                                .put("mode", "followup"),
                                                        ),
                                                    ),
                                            ),
                                        )
                                        .put(
                                            "openRequests",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("requestId", "resend:run-9")
                                                    .put("runId", "run-9")
                                                    .put("kind", "resend")
                                                    .put("summary", "Not sure the last message reached the agent. Resend or drop it?"),
                                            ),
                                        ),
                                ),
                        ),
                    )
                    .toString()
                LiveGoatCoreClient.METHOD_CHANGE_THREAD -> true to "{}"
                LiveGoatCoreClient.METHOD_RESOLVE_REQUEST -> {
                    val p = JSONObject(rpc.paramsJson)
                    resolvePayloads.add(p)
                    resendResolved = true
                    true to "{}"
                }
                else -> true to "{}"
            }
        }

        val scopedKey = "$HUB_ENV::thr_resend"
        val vm = ThreadViewModel(scopedKey, client, backgroundScope, includeLegacyPresentationRows = false)
        val feedController = ThreadFeedController(scopedKey, client, backgroundScope)
        runCurrent()

        // 1. Hydrated from checkpoint.fold.heldInputs + openRequests(kind=="resend")
        val pending = feedController.uiState.value.pendingResend
        assertNotNull("Unconfirmed resend card must appear from checkpoint.fold", pending)
        assertEquals("resend:run-9", pending!!.requestId)
        assertEquals("Please refactor the model switch", pending.heldInputs.single().text)
        assertTrue("Resend must NOT be misprojected as a generic question", client.observeThread(scopedKey).value?.openQuestions().orEmpty().isEmpty())

        // 2. Attempting provider switch while blocked fails, rolls back optimistic selection, and shows blocker banner
        vm.updateComposerSelection(ComposerSelection("gpt-5.4", "GPT-5.4", providerInstanceId = "codex"))
        runCurrent()
        assertEquals("Failed switch must roll back to claude-opus-4-6", "claude-opus-4-6", vm.uiState.value.composerSelection.modelId)
        assertTrue(
            "Switch blocker feedback banner must be visible",
            ThreadHeldInputsParser.isResendSwitchBlockerMessage(vm.uiState.value.feedbackMessage),
        )

        // 3. Tapping Drop sends canonical resolve_request { outcome: "dropped" } and clears stale blocker banner
        feedController.respondToResend(
            requestId = "resend:run-9",
            resend = false,
            onResolved = { vm.clearResendSwitchFeedback(); feedController.dismissError() },
        )
        runCurrent()
        assertEquals(1, resolvePayloads.size)
        assertEquals("thr_resend", resolvePayloads.single().getString("threadId"))
        assertEquals("resend:run-9", resolvePayloads.single().getString("requestId"))
        assertEquals("dropped", resolvePayloads.single().getString("outcome"))
        assertEquals(null, feedController.uiState.value.pendingResend)
        assertEquals("Stale switch error banner must clear after Drop", null, vm.uiState.value.feedbackMessage)

        // 4. Provider switch now succeeds cleanly
        vm.updateComposerSelection(ComposerSelection("gpt-5.4", "GPT-5.4", providerInstanceId = "codex"))
        runCurrent()
        assertEquals("gpt-5.4", vm.uiState.value.composerSelection.modelId)
        assertEquals("codex", vm.uiState.value.composerSelection.providerInstanceId)

        // 5. Live request.opened(kind=="resend") & request.resolved(outcome=="resend") update snapshot live
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr_resend")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 8L)
                        .put("type", "request.opened")
                        .put("requestId", "resend:run-10")
                        .put("runId", "run-10")
                        .put("kind", "resend")
                        .put("summary", "Engine restart left message unconfirmed"),
                )
                .toString(),
        )
        runCurrent()
        assertEquals("resend:run-10", feedController.uiState.value.pendingResend?.requestId)

        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr_resend")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 9L)
                        .put("type", "request.resolved")
                        .put("requestId", "resend:run-10")
                        .put("outcome", "resend"),
                )
                .toString(),
        )
        runCurrent()
        assertEquals(null, feedController.uiState.value.pendingResend)

        // 6. Verify EN and KO banner copy parity
        val en = unconfirmedResendCopy(Locale.ENGLISH)
        val ko = unconfirmedResendCopy(Locale.KOREAN)
        assertEquals("Unconfirmed message", en.title)
        assertEquals("Resend", en.resendLabel)
        assertEquals("Drop", en.dropLabel)
        assertEquals("확인되지 않은 메시지", ko.title)
        assertEquals("다시 보내기", ko.resendLabel)
        assertEquals("버리기", ko.dropLabel)
    }

    @Test
    fun mode3c_remoteResendButtonRoutesCanonicalResolveRequestWithMachineRef() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachClient(bridge, dispatcher)
        runCurrent()

        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 1)
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                            .put("state", "online"),
                    ),
                )
                .toString(),
        )
        runCurrent()

        var capturedResolve: JSONObject? = null
        bridge.rpcResponder = { rpc ->
            if (rpc.method == LiveGoatCoreClient.METHOD_RESOLVE_REQUEST) {
                capturedResolve = JSONObject(rpc.paramsJson)
            }
            true to "{}"
        }

        val res = ThreadHeldInputsParser.resolveResendRequestRpc(
            coreClient = client,
            threadId = "goat2-remote:$REMOTE_NODE:thr_remote_hold",
            requestId = "resend:run-remote-1",
            resend = true,
        )
        runCurrent()
        assertEquals(CoreActionResult.Accepted, res)
        val payload = requireNotNull(capturedResolve) { "resolve_request must be dispatched for remote resend" }
        assertEquals("thr_remote_hold", payload.getString("threadId"))
        assertEquals("resend:run-remote-1", payload.getString("requestId"))
        assertEquals("resend", payload.getString("outcome"))
        assertEquals(REMOTE_NODE, payload.optJSONObject("machine")?.optString("nodeId"))
    }

    @Test
    fun mode4_confirmedModelSwitchDoesNotSnapBackOnStaleCardChanged() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachClient(bridge, dispatcher)
        runCurrent()

        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put(
                    "providers",
                    JSONArray().put(
                        JSONObject()
                            .put("instanceId", "claude")
                            .put("driver", "claude")
                            .put("displayName", "Claude")
                            .put(
                                "models",
                                JSONArray()
                                    .put(JSONObject().put("slug", "claude-opus-4-6").put("name", "Claude Opus 4.6"))
                                    .put(JSONObject().put("slug", "claude-sonnet-4-6").put("name", "Claude Sonnet 4.6")),
                            ),
                    ),
                )
                .toString(),
        )
        val initialCard = JSONObject()
            .put("id", "thr_snap")
            .put("title", "Snap test")
            .put("appliedSeq", 10L)
            .put(
                "engine",
                JSONObject()
                    .put("providerInstanceId", "claude")
                    .put(
                        "modelSelection",
                        JSONObject()
                            .put("instanceId", "claude")
                            .put("model", "claude-opus-4-6")
                            .put("options", JSONArray()),
                    ),
            )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject().put("type", "card_changed").put("card", initialCard).toString(),
        )
        runCurrent()

        val scopedKey = "$HUB_ENV::thr_snap"
        val flow = client.observeThread(scopedKey)
        runCurrent()
        assertEquals("claude-opus-4-6", flow.value?.composerSelection?.modelId)

        // Intercept change_thread and respond ok.
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                LiveGoatCoreClient.METHOD_CHANGE_THREAD -> true to "{}"
                else -> true to "{}"
            }
        }

        val res = client.updateComposerSelection(
            scopedKey,
            ComposerSelection(
                modelId = "claude-sonnet-4-6",
                modelLabel = "Claude Sonnet 4.6",
                providerInstanceId = "claude",
            ),
        )
        runCurrent()
        assertEquals(CoreActionResult.Accepted, res)
        assertEquals("claude-sonnet-4-6", flow.value?.composerSelection?.modelId)

        // Now simulate a stale pre-write card_changed (same seq=10, or seq=11 from an interleaved non-model event)
        // carrying the OLD model claude-opus-4-6!
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put("card", JSONObject(initialCard.toString()).put("unread", true))
                .toString(),
        )
        runCurrent()
        assertEquals(
            "Stale card_changed with appliedSeq==baselineSeq must NOT snap model back to claude-opus-4-6",
            "claude-sonnet-4-6",
            flow.value?.composerSelection?.modelId,
        )

        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put("card", JSONObject(initialCard.toString()).put("appliedSeq", 11L).put("unread", false))
                .toString(),
        )
        runCurrent()
        assertEquals(
            "Interleaved pre-echo card_changed carrying previous model must NOT snap model back",
            "claude-sonnet-4-6",
            flow.value?.composerSelection?.modelId,
        )

        // Stale checkpoint via live thread_event (appliedSeq=10) must also NOT snap model back.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr_snap")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 10L)
                        .put("type", "checkpoint")
                        .put("card", initialCard)
                        .put("fold", JSONObject().put("heldInputs", JSONArray()).put("openRequests", JSONArray())),
                )
                .toString(),
        )
        runCurrent()
        assertEquals(
            "Stale checkpoint line carrying previous model must NOT snap model back",
            "claude-sonnet-4-6",
            flow.value?.composerSelection?.modelId,
        )

        // Once the host echoes the new model at seq=12, subsequent legitimate changes from another device apply cleanly.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject(initialCard.toString())
                        .put("appliedSeq", 12L)
                        .put(
                            "engine",
                            JSONObject()
                                .put("providerInstanceId", "claude")
                                .put("modelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-sonnet-4-6")),
                        ),
                )
                .toString(),
        )
        runCurrent()
        assertEquals("claude-sonnet-4-6", flow.value?.composerSelection?.modelId)

        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject(initialCard.toString())
                        .put("appliedSeq", 13L)
                        .put(
                            "engine",
                            JSONObject()
                                .put("providerInstanceId", "claude")
                                .put("modelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4-6")),
                        ),
                )
                .toString(),
        )
        runCurrent()
        assertEquals(
            "Legitimate subsequent switch from another device after echo must apply",
            "claude-opus-4-6",
            flow.value?.composerSelection?.modelId,
        )
    }

    @Test
    fun mode4b_inFlightSwitchProtectsOptimisticSelectionAndRollsBackCleanlyOnError() {
        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_000L }
        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        var nowMs = 1_000L
        val models = LiveThreadModels(catalog, flows, clockMs = { nowMs })
        val key = "$HUB_ENV::thr_inflight"
        flows[key] = MutableStateFlow(ThreadDetailSnapshot(key, "Inflight", HUB_NAME, "", false, emptyList()))

        val oldCard = JSONObject()
            .put("appliedSeq", 20L)
            .put(
                "engine",
                JSONObject()
                    .put("providerInstanceId", "claude")
                    .put("modelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4-6")),
            )
        models.card(key, oldCard)
        assertEquals("claude-opus-4-6", models.current(key).modelId)

        val token = models.beginLocalSwitch(
            key,
            ComposerSelection("claude-sonnet-4-6", "Claude Sonnet 4.6", providerInstanceId = "claude"),
        )
        assertEquals("claude-sonnet-4-6", models.current(key).modelId)

        // Concurrent card_changed arriving while RPC is in flight must NOT clobber optimistic selection.
        models.card(key, JSONObject(oldCard.toString()).put("appliedSeq", 21L))
        assertEquals("claude-sonnet-4-6", models.current(key).modelId)

        // Rollback restores latest host selection cleanly.
        models.rollbackLocalSwitch(key, token)
        assertEquals("claude-opus-4-6", models.current(key).modelId)
    }

    @Test
    fun mode5_remoteGoat2ThreadUsesRemoteCatalogAndRoutesMachineInChangeThread() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachClient(bridge, dispatcher)
        runCurrent()

        // Hub has codex-hub; Remote has claude-remote with effort descriptor.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put(
                    "providers",
                    JSONArray().put(
                        JSONObject()
                            .put("instanceId", "codex-hub")
                            .put("driver", "codex")
                            .put("displayName", "Codex Hub")
                            .put(
                                "models",
                                JSONArray().put(JSONObject().put("slug", "claude-sonnet-4-6").put("name", "Hub Shadow")),
                            ),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 1)
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                            .put("state", "online")
                            .put("running", 1),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                .put(
                    "providers",
                    JSONArray().put(
                        JSONObject()
                            .put("instanceId", "claude-remote")
                            .put("driver", "claude")
                            .put("displayName", "Claude Remote")
                            .put(
                                "probe",
                                JSONObject().put(
                                    "models",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("slug", "claude-sonnet-4-6")
                                            .put("name", "Claude Sonnet 4.6")
                                            .put(
                                                "capabilities",
                                                JSONObject().put(
                                                    "optionDescriptors",
                                                    JSONArray().put(
                                                        JSONObject()
                                                            .put("id", "effort")
                                                            .put("role", "reasoning")
                                                            .put("type", "select")
                                                            .put(
                                                                "options",
                                                                JSONArray().put(
                                                                    JSONObject().put("id", "high").put("label", "High"),
                                                                ),
                                                            ),
                                                    ),
                                                ),
                                            ),
                                    ),
                                ),
                            ),
                    ),
                )
                .toString(),
        )
        runCurrent()

        var sentChangeThread: JSONObject? = null
        bridge.rpcResponder = { rpc ->
            if (rpc.method == LiveGoatCoreClient.METHOD_CHANGE_THREAD) {
                sentChangeThread = JSONObject(rpc.paramsJson)
            }
            true to "{}"
        }

        val remoteThreadKey = "goat2-remote:$REMOTE_NODE:thr_remote_99"
        val res = client.updateComposerSelection(
            remoteThreadKey,
            ComposerSelection(
                modelId = "claude-sonnet-4-6",
                modelLabel = "Claude Sonnet 4.6",
                effort = "High",
                providerInstanceId = null,
            ),
        )
        runCurrent()

        assertEquals(CoreActionResult.Accepted, res)
        val sent = requireNotNull(sentChangeThread) { "change_thread frame must be sent for goat2-remote thread" }
        assertEquals("thr_remote_99", sent.getString("threadId"))
        assertEquals(REMOTE_NODE, sent.optJSONObject("machine")?.optString("nodeId"))
        val ms = sent.getJSONObject("modelSelection")
        assertEquals("Must use remote machine's providerInstanceId, not Hub's", "claude-remote", ms.getString("instanceId"))
        assertEquals("claude-sonnet-4-6", ms.getString("model"))
        val opts = ms.optJSONArray("options")
        assertNotNull(opts)
        assertEquals("effort", opts!!.getJSONObject(0).getString("id"))
        assertEquals("high", opts.getJSONObject(0).getString("value"))
    }

    private companion object {
        const val HUB_ENV = "env-hub-1"
        const val HUB_NAME = "MacBook Hub"
        const val REMOTE_NODE = "node-linux-gpu"
        const val REMOTE_NAME = "Linux GPU"
    }
}
