package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectHostRpcUniFfi
import si.goat.mobile.core.ffi.DirectMobileWireUniFfi
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustActiveRemoteSubscription
import si.goat.mobile.core.ffi.RustHydratedThreadMetadata
import si.goat.mobile.core.ffi.RustPlannedRemoteSubscriptionFrame
import si.goat.mobile.core.ffi.RustRemoteCommandBlock
import si.goat.mobile.core.ffi.RustRemoteCommandGateFlags
import si.goat.mobile.core.ffi.RustRemoteFleetPeerInput
import si.goat.mobile.core.ffi.RustRemoteGateCheckResult
import si.goat.mobile.core.ffi.RustRemoteSubscriptionCapabilities
import si.goat.mobile.core.ffi.RustRemoteSubscriptionPlan
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTopic
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTransportMode
import si.goat.mobile.core.ffi.RustResolvedCardMetadata
import si.goat.mobile.core.ffi.RustRoutedRpcEnvelope
import si.goat.mobile.core.ffi.RustRoutedRpcResult
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ProviderApprovalDecision
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.Locale

/** Delivery state matching Rust `FfiFeedRowDeliveryState` (`RS-8`). */
internal enum class FeedRowDeliveryState(val rustEnumName: String) {
    QUEUED("QUEUED"), SENDING("SENDING"), SENT("SENT"), DELIVERED("DELIVERED"), READ("READ"), FAILED("FAILED"),
}

/** Row input matching Rust `FfiFeedReadReceiptRow` (`RS-8`). */
internal data class FeedReadReceiptRow(val id: String, val isUser: Boolean, val delivery: FeedRowDeliveryState)

/** Outcome of R-19A canonical routed RPC validation and `machine` injection/stripping. */
internal sealed interface RoutedRpcParamsOutcome {
    data class Allowed(
        val wireParams: JSONObject,
        val injectedMachine: MobileWireFfi.WireMachineRef? = null,
        val envelope: RustRoutedRpcEnvelope? = null,
    ) : RoutedRpcParamsOutcome

    data class Rejected(val code: String, val reason: String) : RoutedRpcParamsOutcome
}

/**
 * Rust `mobile_wire_ffi` (`RS-9`), `mobile_ui_contracts_ffi` (`RS-8`), `rpc_ffi` (`R-19A`), and
 * `remote_catalog_ffi` (`R-19B`) UniFFI facade with deterministic `uniffiStub` JVM fallback.
 */
internal object MobileWireFfi {
    data class PairedHost(val environmentId: String, val penNodeId: String? = null, val displayName: String? = null)
    data class WireMachineRef(val nodeId: String, val name: String)
    data class ParsedRemoteThreadId(val machineNodeId: String, val rawThreadId: String)
    data class ContractValidation(val valid: Boolean, val errorCode: String? = null, val reason: String? = null)

    /** Injectable seam for verifying Rust FFI delegation in JVM unit tests without `.so`. */
    interface Adapter {
        fun isValidHostEnvironmentId(raw: String): Boolean? = null
        fun isValidPenNodeId(raw: String): Boolean? = null
        fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? = null
        fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String? = null
        fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? = null
        fun resolvePenRelays(relays: List<String>, directEndpoints: List<String>, defaultRelays: List<String>): List<String>? = null
        fun isAssistantMarkdownStream(streamKind: String?): Boolean? = null
        fun isNoReplySuppressed(text: String): Boolean? = null
        fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? = null
        fun projectThreadCaughtUpJson(rawJson: String): String? = null
        fun projectBoardReadResultJson(rawJson: String): String? = null
        fun projectBoardUpdateJson(rawJson: String): String? = null
        fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation? = null
        fun buildRoutedRpcEnvelopeWithGates(
            method: String, paramsJson: String, targetNodeId: String, targetMachineName: String?,
            transportEnvId: String, reqId: String, clientRequestId: String?, gateFlags: RustRemoteCommandGateFlags?,
        ): RustRoutedRpcResult? = null
        fun checkRemoteCommandGate(
            method: String, paramsJson: String, machine: WireMachineRef?, gateFlags: RustRemoteCommandGateFlags,
        ): RustRemoteGateCheckResult? = null
        fun parseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? = null
        fun classifyClientFrameMachineSupport(method: String): String? = null
        fun remoteCatalogLookupCardMetadata(
            rawCardIndexes: Any?, nodeId: String?, rawThreadId: String, transportEnvironmentId: String?, machineNamesJson: String?,
        ): RustResolvedCardMetadata? = null
        fun remoteCatalogParseCardMetadataJson(
            cardJson: String, fallbackNodeId: String?, transportEnvironmentId: String?, cardSeq: Long, updatedAtMs: Long, machineNamesJson: String?,
        ): RustResolvedCardMetadata? = null
        fun remoteCatalogHydrateReadPage(
            readPageJson: String, requestedNodeId: String?, requestedThreadId: String, existingCard: RustResolvedCardMetadata?, machineNamesJson: String?,
        ): RustHydratedThreadMetadata? = null
        fun remoteCatalogHydrateReadPageIntoIndexes(
            rawCardIndexes: Any?, readPageJson: String, requestedNodeId: String?, requestedThreadId: String,
            transportEnvironmentId: String?, machineNamesJson: String?, updatedAtMs: Long,
        ): RustHydratedThreadMetadata? = null
        fun remoteCatalogMergeHydratedMetadata(
            current: RustHydratedThreadMetadata, incoming: RustHydratedThreadMetadata,
        ): RustHydratedThreadMetadata? = null
        fun remoteCatalogSynthesizeShellCard(hydrated: RustHydratedThreadMetadata, updatedAtMs: Long): RustShellCardV3Record? = null
        fun remoteCatalogParseHostStatusCapabilities(hostStatusJson: String): RustRemoteSubscriptionCapabilities? = null
        fun remoteCatalogPlanPeerSubscriptions(
            transportEnvironmentId: String, peers: List<RustRemoteFleetPeerInput>, capabilities: RustRemoteSubscriptionCapabilities,
            requestedTopics: List<RustRemoteSubscriptionTopic>, activeSubscriptions: List<RustActiveRemoteSubscription>,
            transportMode: RustRemoteSubscriptionTransportMode,
        ): RustRemoteSubscriptionPlan? = null
        fun remoteCatalogPlanDirectPeerSubscriptions(
            peerNodeId: String, displayName: String, requestedTopics: List<RustRemoteSubscriptionTopic>,
        ): List<RustPlannedRemoteSubscriptionFrame>? = null
    }

    @Volatile private var testAdapter: Adapter? = null
    fun setTestAdapter(adapter: Adapter?) { testAdapter = adapter }
    fun resetTestAdapter() { testAdapter = null }

    private val UUID_REGEX = Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
    private val WIRE_ID_REGEX = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
    private val PEN_NODE_ID_REGEX = Regex("^[A-Z2-7]{26}$")
    private val EXACT_SILENT_MARKERS = setOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply")
    private val NO_REPLY_PHRASES = setOf(
        "no response", "no reply", "no final message", "no further response",
        "no response needed", "no reply needed", "응답 없음", "답변 없음",
    )
    private const val NO_REPLY_WRAPPING = "()[]<>\"'*_.!…-—–。`~“”‘’"
    private val RESERVED_ENVELOPE_KEYS = arrayOf("type", "reqId", "clientRequestId", "subId")
    private val THREAD_ID_FIELDS = arrayOf("threadId", "targetThreadId", "parentThreadId", "sideChatOf")
    private val LOCAL_ONLY_METHODS = setOf(
        "cancel_project_clone", "checkpoint_redo", "checkpoint_restore", "list_app_event_attempts",
        "list_app_event_catalog", "list_bot_notes", "list_webhook_deliveries", "locate_thread",
        "proactive_action", "read_appearance", "replay_webhook_delivery", "test_app_event_task",
        "test_webhook_task", "write_bot_notes", "subscribe_fleet_usage", "subscribe_project_clones",
        "subscribe_pull_request_refreshes",
    )
    private val REQUIRED_MACHINE_METHODS = setOf(
        "get_machine_new_thread_options", "open_machine", "retry_machine", "set_machine_enabled", "set_machine_interest",
    )
    private val REFUSED_REMOTE_METHODS = setOf("rewind_branch", "switch_branch")
    private val PANEL_METHODS = setOf(
        "forge_providers", "git_apply_patch", "git_checkout_branch", "git_create_branch", "git_delete_branch",
        "git_init", "git_prepare_pull_request_thread", "git_run_action", "git_status", "publish_repository",
        "pull_request_diff", "pull_request_diff_file_contents", "pull_request_get", "pull_request_linked_threads",
        "pull_request_list", "terminal_clear", "terminal_close", "terminal_list", "terminal_open", "terminal_restart",
        "workspace_asset_url", "workspace_git_status", "workspace_list_entries", "workspace_read_file",
        "workspace_search_contents", "workspace_search_entries", "workspace_write_file",
    )

    fun isValidHostEnvironmentId(raw: String): Boolean {
        testAdapter?.isValidHostEnvironmentId(raw)?.let { return it }
        DirectMobileWireUniFfi.isValidHostEnvironmentId(raw)?.let { return it }
        val t = raw.trim()
        return t.isNotEmpty() && !PEN_NODE_ID_REGEX.matches(t) && UUID_REGEX.matches(t)
    }

    fun isValidPenNodeId(raw: String): Boolean {
        testAdapter?.isValidPenNodeId(raw)?.let { return it }
        DirectMobileWireUniFfi.isValidPenNodeId(raw)?.let { return it }
        return PEN_NODE_ID_REGEX.matches(raw.trim())
    }

    fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? {
        testAdapter?.parseRemoteThreadId(threadId)?.let { return it }
        when (val d = DirectMobileWireUniFfi.parseRemoteThreadId(threadId)) {
            is DirectMobileWireUniFfi.ParseRemoteThreadIdResult.Resolved -> return d.value
            DirectMobileWireUniFfi.ParseRemoteThreadIdResult.Unavailable -> Unit
        }
        if (!threadId.startsWith("goat2-remote:")) return null
        val rest = threadId.removePrefix("goat2-remote:")
        val sep = rest.indexOf(':')
        if (sep <= 0 || sep >= rest.lastIndex) return null
        val nodeId = decodeUriComponentStrict(rest.substring(0, sep)) ?: return null
        val rawTid = rest.substring(sep + 1)
        return if (nodeId.isNotEmpty() && rawTid.isNotEmpty()) ParsedRemoteThreadId(nodeId, rawTid) else null
    }

    fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String {
        testAdapter?.encodeRemoteThreadId(nodeId, rawThreadId)?.let { return it }
        DirectMobileWireUniFfi.encodeRemoteThreadId(nodeId, rawThreadId)?.let { return it }
        return "goat2-remote:${encodeUriComponentStrict(nodeId)}:$rawThreadId"
    }

    fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? {
        testAdapter?.resolveMachineRef(targetEnvId, pairedHosts)?.let { return it }
        when (val d = DirectMobileWireUniFfi.resolveMachineRef(targetEnvId, pairedHosts)) {
            is DirectMobileWireUniFfi.ResolveMachineRefResult.Resolved -> return d.value
            DirectMobileWireUniFfi.ResolveMachineRefResult.Rejected -> return null
            DirectMobileWireUniFfi.ResolveMachineRefResult.Unavailable -> Unit
        }
        val t = targetEnvId.trim()
        if (t.isEmpty() || isValidPenNodeId(t)) return null
        if (pairedHosts.any { it.penNodeId == t && it.environmentId != t }) return null
        val name = pairedHosts.firstOrNull { it.environmentId == t }?.displayName?.trim()?.ifEmpty { null } ?: t
        return WireMachineRef(t, name)
    }

    fun resolvePenRelays(relays: List<String>, directEndpoints: List<String>, defaultRelays: List<String>): List<String> {
        testAdapter?.resolvePenRelays(relays, directEndpoints, defaultRelays)?.let { return it }
        DirectMobileWireUniFfi.resolvePenRelays(relays, directEndpoints, defaultRelays)?.let { return it }
        val clean = relays.map(String::trim).filter(String::isNotEmpty)
        if (clean.isNotEmpty()) return clean
        return if (directEndpoints.any { it.trim().isNotEmpty() }) emptyList() else defaultRelays.map(String::trim).filter(String::isNotEmpty)
    }

    fun isAssistantMarkdownStream(streamKind: String?): Boolean {
        testAdapter?.isAssistantMarkdownStream(streamKind)?.let { return it }
        DirectMobileWireUniFfi.isAssistantMarkdownStream(streamKind)?.let { return it }
        val t = streamKind?.trim().orEmpty()
        return t.isEmpty() || t == "assistant_text"
    }

    fun isNoReplySuppressed(text: String): Boolean {
        testAdapter?.isNoReplySuppressed(text)?.let { return it }
        DirectMobileWireUniFfi.isNoReplySuppressed(text)?.let { return it }
        val t = text.trim()
        if (t.isEmpty()) return false
        val low = t.lowercase(Locale.US)
        if (low in EXACT_SILENT_MARKERS || (low.startsWith("[silent]") && (low.length == 8 || low[8].isWhitespace()))) return true
        val stripped = t.trim { it.isWhitespace() || it in NO_REPLY_WRAPPING }.lowercase(Locale.US)
        return stripped in EXACT_SILENT_MARKERS || stripped in NO_REPLY_PHRASES
    }

    fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? {
        testAdapter?.resolveLatestReadUserRowId(rows)?.let { return it }
        when (val d = DirectMobileWireUniFfi.resolveLatestReadUserRowId(rows)) {
            is DirectMobileWireUniFfi.LatestReadRowResult.Resolved -> return d.rowId
            DirectMobileWireUniFfi.LatestReadRowResult.Unavailable -> Unit
        }
        return rows.lastOrNull { it.isUser && it.delivery == FeedRowDeliveryState.READ && it.id.isNotBlank() }?.id
    }

    fun projectThreadCaughtUpJson(rawJson: String): String? =
        testAdapter?.projectThreadCaughtUpJson(rawJson) ?: DirectMobileWireUniFfi.projectThreadCaughtUpJson(rawJson)

    fun projectBoardReadResultJson(rawJson: String): String? =
        testAdapter?.projectBoardReadResultJson(rawJson) ?: DirectMobileWireUniFfi.projectBoardReadResultJson(rawJson)

    fun projectBoardUpdateJson(rawJson: String): String? =
        testAdapter?.projectBoardUpdateJson(rawJson) ?: DirectMobileWireUniFfi.projectBoardUpdateJson(rawJson)

    fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation =
        testAdapter?.validatePhoneClientFrame(method, paramsJson)
            ?: DirectMobileWireUniFfi.validatePhoneClientFrame(method, paramsJson)
            ?: ContractValidation(valid = true)

    // ---- R-19A: Remote Command Gates & Canonical Routed RPC Envelopes ----

    fun defaultRemoteCommandGateFlags(): RustRemoteCommandGateFlags =
        DirectHostRpcUniFfi.defaultRemoteCommandGateFlags() ?: RustRemoteCommandGateFlags()

    fun allSupportedRemoteCommandGateFlags(): RustRemoteCommandGateFlags =
        DirectHostRpcUniFfi.allSupportedRemoteCommandGateFlags() ?: RustRemoteCommandGateFlags(
            remotePanels = true, remoteSettings = true, remoteStorageSupported = true, remoteProviderSetup = true,
            remoteProviderFlowsSupported = true, remoteMcpEdit = true, remoteSourceControl = true,
            remoteComputerUse = true, remoteDevices = true, remoteSecrets = true, remoteMemory = true,
            remoteFleetRouting = true, remoteBots = true, remoteSkillsMcp = true,
        )

    fun buildRoutedRpcEnvelope(
        method: String, paramsJson: String, targetNodeId: String, transportEnvId: String,
        reqId: String, clientRequestId: String?,
    ): RustRoutedRpcResult = buildRoutedRpcEnvelopeWithGates(
        method, paramsJson, targetNodeId, null, transportEnvId, reqId, clientRequestId, null,
    )

    fun buildRoutedRpcEnvelopeWithGates(
        method: String, paramsJson: String, targetNodeId: String, targetMachineName: String?,
        transportEnvId: String, reqId: String, clientRequestId: String?, gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult {
        testAdapter?.buildRoutedRpcEnvelopeWithGates(
            method, paramsJson, targetNodeId, targetMachineName, transportEnvId, reqId, clientRequestId, gateFlags,
        )?.let { return it }
        return DirectMobileWireUniFfi.buildRoutedRpcEnvelopeWithGates(
            method, paramsJson, targetNodeId, targetMachineName, transportEnvId, reqId, clientRequestId, gateFlags,
        )
    }

    fun checkRemoteCommandGate(
        method: String, paramsJson: String, machine: WireMachineRef?, gateFlags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult {
        testAdapter?.checkRemoteCommandGate(method, paramsJson, machine, gateFlags)?.let { return it }
        val direct = DirectMobileWireUniFfi.checkRemoteCommandGate(method, paramsJson, machine, gateFlags)
        if (direct != RustRemoteGateCheckResult.Unavailable) return direct
        return evaluateStubRemoteGate(method, paramsJson, machine, gateFlags)
    }

    fun parseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? {
        testAdapter?.parseRemoteGateFlagsJson(hostStatusJson)?.let { return it }
        DirectMobileWireUniFfi.parseRemoteGateFlagsJson(hostStatusJson)?.let { return it }
        val obj = runCatching { JSONObject(hostStatusJson) }.getOrNull() ?: return null
        if (obj.optString("type", "") != "host_status") return null
        fun flag(k: String) = obj.opt(k) == true
        return RustRemoteCommandGateFlags(
            remotePanels = flag("remotePanels"), remoteSettings = flag("remoteSettings"),
            remoteStorageSupported = flag("remoteStorage"), remoteProviderSetup = flag("remoteProviderSetup"),
            remoteProviderFlowsSupported = flag("remoteProviderFlows"), remoteMcpEdit = flag("remoteMcpEdit"),
            remoteSourceControl = flag("remoteSourceControl"), remoteComputerUse = flag("remoteComputerUse"),
            remoteDevices = flag("remoteDevices"), remoteSecrets = flag("remoteSecrets"),
            remoteMemory = flag("remoteMemory"), remoteFleetRouting = flag("remoteFleetRouting"),
            remoteBots = flag("remoteBots"), remoteSkillsMcp = flag("remoteSkillsMcp"),
        )
    }

    fun classifyClientFrameMachineSupport(method: String): String? {
        testAdapter?.classifyClientFrameMachineSupport(method)?.let { return it }
        DirectMobileWireUniFfi.classifyClientFrameMachineSupport(method)?.let { return it }
        return when {
            method in LOCAL_ONLY_METHODS || method.startsWith("notes.") -> "local_only"
            method in REQUIRED_MACHINE_METHODS -> "required_machine_ref"
            method in REFUSED_REMOTE_METHODS -> "machine_scoped_but_refused"
            method == "desktop_screen_attach" -> "screen_relay_machine"
            else -> "optional_machine_ref"
        }
    }

    fun methodSupportsRemoteMachine(method: String): Boolean {
        testAdapter?.classifyClientFrameMachineSupport(method)?.let {
            return it == "optional_machine_ref" || it == "required_machine_ref"
        }
        DirectMobileWireUniFfi.methodSupportsRemoteMachine(method)?.let { return it }
        val kind = classifyClientFrameMachineSupport(method)
        return kind == "optional_machine_ref" || kind == "required_machine_ref"
    }

    /**
     * Canonical R-19A routed RPC parameter preparation: delegates to Rust
     * `wireBuildRoutedRpcEnvelopeWithGates` when available, with strict fail-closed `uniffiStub`
     * parity for headless JVM unit tests.
     */
    fun prepareRoutedRpcParams(
        method: String,
        params: JSONObject,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags? = null,
        reqId: String = "req-r19a",
    ): RoutedRpcParamsOutcome {
        val cleanTarget = targetNodeId.trim()
        val cleanTransport = transportEnvId.trim()
        val cleanName = sanitizeDisplayName(targetMachineName)
        when (
            val rust = buildRoutedRpcEnvelopeWithGates(
                method, params.toString(), cleanTarget, cleanName, cleanTransport, reqId, clientRequestId, gateFlags,
            )
        ) {
            is RustRoutedRpcResult.Ok -> {
                val out = runCatching { JSONObject(rust.envelope.payloadJson) }.getOrElse { JSONObject(params.toString()) }
                RESERVED_ENVELOPE_KEYS.forEach(out::remove)
                return RoutedRpcParamsOutcome.Allowed(out, rust.envelope.injectedMachine, rust.envelope)
            }
            is RustRoutedRpcResult.Rejected -> {
                val code = if (rust.code.equals("LocalOnlyRemoteAttempt", ignoreCase = true)) "local_ui_only" else rust.code
                return RoutedRpcParamsOutcome.Rejected(code, rust.reason)
            }
            RustRoutedRpcResult.Unavailable -> Unit
        }
        if (cleanTarget.isEmpty() || !WIRE_ID_REGEX.matches(cleanTarget) || isValidPenNodeId(cleanTarget)) {
            return RoutedRpcParamsOutcome.Rejected("invalid_request", "Invalid or Pen-conflated target machine id.")
        }
        if (cleanTransport.isEmpty() || !WIRE_ID_REGEX.matches(cleanTransport) || isValidPenNodeId(cleanTransport)) {
            return RoutedRpcParamsOutcome.Rejected("invalid_request", "Invalid or Pen-conflated transport environment id.")
        }
        for (key in RESERVED_ENVELOPE_KEYS) {
            if (params.has(key)) return RoutedRpcParamsOutcome.Rejected("invalid_request", "params must not override reserved key '$key'.")
        }
        for (field in THREAD_ID_FIELDS) {
            val v = if (params.has(field) && !params.isNull(field)) params.optString(field, "").trim() else ""
            if (v.startsWith("goat2-remote:") || parseRemoteThreadId(v) != null) {
                return RoutedRpcParamsOutcome.Rejected("invalid_request", "$field must not carry unparsed goat2-remote: prefix.")
            }
        }
        val support = classifyClientFrameMachineSupport(method)
        val isRemote = cleanTarget != cleanTransport
        val out = JSONObject(params.toString())
        val hasRawMachine = out.has("machine") && !out.isNull("machine")
        val existingMachine = if (hasRawMachine && !(support == "screen_relay_machine" && !isRemote)) {
            out.optJSONObject("machine")
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine must be a { nodeId, name } object.")
        } else null
        if (existingMachine != null) {
            val existingNode = existingMachine.optString("nodeId", "").trim()
            if (existingNode.isEmpty() || isValidPenNodeId(existingNode)) {
                return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.nodeId is invalid or Pen-conflated.")
            }
            if (existingNode != cleanTarget) {
                return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.nodeId conflicts with targetNodeId.")
            }
        }
        val resolvedName = sanitizeDisplayName(existingMachine?.optString("name", "")) ?: cleanName ?: cleanTarget
        if (isRemote) {
            when (support) {
                "local_only", "screen_relay_machine" ->
                    return RoutedRpcParamsOutcome.Rejected("local_ui_only", "$method is only supported on a direct local host.")
                "machine_scoped_but_refused" ->
                    return RoutedRpcParamsOutcome.Rejected("remote_unsupported", "$method does not support remote execution.")
                null -> return RoutedRpcParamsOutcome.Rejected("unknown_remote_method", "Unknown remote method '$method'.")
            }
            val machineRef = WireMachineRef(cleanTarget, resolvedName)
            if (gateFlags != null) {
                when (val gate = checkRemoteCommandGate(method, out.toString(), machineRef, gateFlags)) {
                    is RustRemoteGateCheckResult.Blocked -> return RoutedRpcParamsOutcome.Rejected(gate.block.code, gate.block.detailMessage)
                    is RustRemoteGateCheckResult.Rejected -> return RoutedRpcParamsOutcome.Rejected("invalid_request", gate.reason)
                    RustRemoteGateCheckResult.Allowed, RustRemoteGateCheckResult.Unavailable -> Unit
                }
            }
            out.put("machine", JSONObject().put("nodeId", machineRef.nodeId).put("name", machineRef.name))
            return RoutedRpcParamsOutcome.Allowed(out, machineRef)
        }
        return when (support) {
            "required_machine_ref" -> {
                val ref = WireMachineRef(cleanTarget, resolvedName)
                out.put("machine", JSONObject().put("nodeId", ref.nodeId).put("name", ref.name))
                RoutedRpcParamsOutcome.Allowed(out, ref)
            }
            "optional_machine_ref", "machine_scoped_but_refused" -> {
                out.remove("machine")
                RoutedRpcParamsOutcome.Allowed(out, null)
            }
            "local_only" -> {
                if (existingMachine != null) RoutedRpcParamsOutcome.Rejected("local_ui_only", "$method does not accept machine.")
                else RoutedRpcParamsOutcome.Allowed(out, null)
            }
            else -> RoutedRpcParamsOutcome.Allowed(out, null)
        }
    }

    // ---- R-19B: Remote Catalog Lookup, read_page Hydration & Peer Subscription Planner ----

    fun remoteCatalogLookupCardMetadata(
        rawCardIndexes: Any?, nodeId: String?, rawThreadId: String, transportEnvironmentId: String?, machineNamesJson: String? = null,
    ): RustResolvedCardMetadata? =
        testAdapter?.remoteCatalogLookupCardMetadata(rawCardIndexes, nodeId, rawThreadId, transportEnvironmentId, machineNamesJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogLookupCardMetadata(
                rawCardIndexes, nodeId, rawThreadId, transportEnvironmentId, machineNamesJson,
            )

    fun remoteCatalogParseCardMetadataJson(
        cardJson: String, fallbackNodeId: String?, transportEnvironmentId: String?, cardSeq: Long, updatedAtMs: Long, machineNamesJson: String? = null,
    ): RustResolvedCardMetadata? =
        testAdapter?.remoteCatalogParseCardMetadataJson(cardJson, fallbackNodeId, transportEnvironmentId, cardSeq, updatedAtMs, machineNamesJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogParseCardMetadataJson(
                cardJson, fallbackNodeId, transportEnvironmentId, cardSeq, updatedAtMs, machineNamesJson,
            )

    fun remoteCatalogHydrateReadPage(
        readPageJson: String, requestedNodeId: String?, requestedThreadId: String, existingCard: RustResolvedCardMetadata?, machineNamesJson: String? = null,
    ): RustHydratedThreadMetadata? =
        testAdapter?.remoteCatalogHydrateReadPage(readPageJson, requestedNodeId, requestedThreadId, existingCard, machineNamesJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPage(
                readPageJson, requestedNodeId, requestedThreadId, existingCard, machineNamesJson,
            )

    fun remoteCatalogHydrateReadPageIntoIndexes(
        rawCardIndexes: Any?, readPageJson: String, requestedNodeId: String?, requestedThreadId: String,
        transportEnvironmentId: String?, machineNamesJson: String? = null, updatedAtMs: Long,
    ): RustHydratedThreadMetadata? =
        testAdapter?.remoteCatalogHydrateReadPageIntoIndexes(
            rawCardIndexes, readPageJson, requestedNodeId, requestedThreadId, transportEnvironmentId, machineNamesJson, updatedAtMs,
        ) ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPageIntoIndexes(
            rawCardIndexes, readPageJson, requestedNodeId, requestedThreadId, transportEnvironmentId, machineNamesJson, updatedAtMs,
        )

    fun remoteCatalogMergeHydratedMetadata(
        current: RustHydratedThreadMetadata, incoming: RustHydratedThreadMetadata,
    ): RustHydratedThreadMetadata? =
        testAdapter?.remoteCatalogMergeHydratedMetadata(current, incoming)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogMergeHydratedMetadata(current, incoming)

    fun remoteCatalogSynthesizeShellCard(hydrated: RustHydratedThreadMetadata, updatedAtMs: Long): RustShellCardV3Record? =
        testAdapter?.remoteCatalogSynthesizeShellCard(hydrated, updatedAtMs)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogSynthesizeShellCard(hydrated, updatedAtMs)

    fun remoteCatalogParseHostStatusCapabilities(hostStatusJson: String): RustRemoteSubscriptionCapabilities? =
        testAdapter?.remoteCatalogParseHostStatusCapabilities(hostStatusJson)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogParseHostStatusCapabilities(hostStatusJson)

    fun remoteCatalogPlanPeerSubscriptions(
        transportEnvironmentId: String, peers: List<RustRemoteFleetPeerInput>, capabilities: RustRemoteSubscriptionCapabilities,
        requestedTopics: List<RustRemoteSubscriptionTopic>, activeSubscriptions: List<RustActiveRemoteSubscription>,
        transportMode: RustRemoteSubscriptionTransportMode,
    ): RustRemoteSubscriptionPlan? =
        testAdapter?.remoteCatalogPlanPeerSubscriptions(
            transportEnvironmentId, peers, capabilities, requestedTopics, activeSubscriptions, transportMode,
        ) ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogPlanPeerSubscriptions(
            transportEnvironmentId, peers, capabilities, requestedTopics, activeSubscriptions, transportMode,
        )

    fun remoteCatalogPlanDirectPeerSubscriptions(
        peerNodeId: String, displayName: String, requestedTopics: List<RustRemoteSubscriptionTopic>,
    ): List<RustPlannedRemoteSubscriptionFrame>? =
        testAdapter?.remoteCatalogPlanDirectPeerSubscriptions(peerNodeId, displayName, requestedTopics)
            ?: DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogPlanDirectPeerSubscriptions(peerNodeId, displayName, requestedTopics)

    private fun evaluateStubRemoteGate(
        method: String, paramsJson: String, machine: WireMachineRef?, flags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult {
        val target = machine ?: return RustRemoteGateCheckResult.Allowed
        if (isValidPenNodeId(target.nodeId) || !WIRE_ID_REGEX.matches(target.nodeId.trim())) {
            return RustRemoteGateCheckResult.Rejected("Invalid target machine nodeId.")
        }
        val obj = runCatching { JSONObject(paramsJson) }.getOrNull() ?: return RustRemoteGateCheckResult.Rejected("Invalid JSON.")
        val hasTid = obj.optString("threadId", "").isNotEmpty() && !obj.isNull("threadId")
        val label = target.name.trim().ifEmpty { target.nodeId }
        fun block(cat: String, code: String, msg: String) = RustRemoteGateCheckResult.Blocked(
            RustRemoteCommandBlock(cat, code, "remote_outdated", msg, false),
        )
        if (!flags.remotePanels && ((method in PANEL_METHODS && !(method == "forge_providers" && !hasTid)) || (method == "list_refs" && hasTid))) {
            return block("panels", "unavailable", "Update host to use remote Files, terminal and Git on $label.")
        }
        if ((method == "run_storage_cleanup" || method == "subscribe_storage_cleanup") && flags.remoteStorageSupported != true) {
            return block("storage", "failed_precondition", "Update host to manage storage on $label.")
        }
        if (method == "forge_providers" && !hasTid && !flags.remoteSourceControl) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        if (method in setOf("computer_use_permissions", "computer_use_install_driver", "list_computer_use_apps", "revoke_computer_use_app") && !flags.remoteComputerUse) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        if (method == "device_settings" && !flags.remoteDevices) return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        if (method in setOf("list_secrets", "create_secret", "rotate_secret", "revoke_secret") && !flags.remoteSecrets) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        if (method.startsWith("memory_") && method != "memory_turn_receipt" && !flags.remoteMemory) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        if (method == "fleet_routing" && !flags.remoteFleetRouting) return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        if (method == "upsert_mcp_server" && !flags.remoteMcpEdit) return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        if (method in setOf("archive_bot", "bot_channel", "create_bot", "delete_bot", "list_bots", "reset_bot_memory", "restore_bot", "slack_channel", "update_bot") && !flags.remoteBots) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        if (method in setOf("patch_mcp_server", "remove_global_skill", "remove_mcp_server", "rescan_global_skills") && !hasTid && !flags.remoteSkillsMcp) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        if (method in setOf("delete_provider_instance", "refresh_providers", "set_provider_instance", "update_settings") && !flags.remoteSettings) {
            return block("settings", "failed_precondition", "Update host to manage settings on $label.")
        }
        return RustRemoteGateCheckResult.Allowed
    }

    internal fun sanitizeDisplayName(raw: String?): String? =
        raw?.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }?.trim()?.take(256)?.takeIf { it.isNotEmpty() }

    private fun encodeUriComponentStrict(value: String): String {
        val hex = "0123456789ABCDEF"
        return buildString(value.length) {
            for (b in value.toByteArray(Charsets.UTF_8)) {
                val c = b.toInt() and 0xFF
                if (c in 'A'.code..'Z'.code || c in 'a'.code..'z'.code || c in '0'.code..'9'.code || c.toChar() in "-_.!~*'()") {
                    append(c.toChar())
                } else {
                    append('%').append(hex[c ushr 4]).append(hex[c and 0x0F])
                }
            }
        }
    }

    private fun decodeUriComponentStrict(encoded: String): String? {
        val bytes = ByteArrayOutputStream()
        var i = 0
        while (i < encoded.length) {
            if (encoded[i] == '%') {
                if (i + 2 >= encoded.length) return null
                bytes.write(encoded.substring(i + 1, i + 3).toIntOrNull(16) ?: return null)
                i += 3
            } else {
                val cp = encoded.codePointAt(i)
                bytes.write(String(Character.toChars(cp)).toByteArray(Charsets.UTF_8))
                i += Character.charCount(cp)
            }
        }
        return runCatching {
            Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes.toByteArray())).toString()
        }.getOrNull()
    }
}

/** Compact Rust-validated `resolve_request` wire builder replacing deleted `LiveRequestWire.kt`. */
internal object LiveRequestWire {
    private fun validated(threadId: String, requestId: String, outcome: String, block: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().put("threadId", threadId).put("requestId", requestId).put("outcome", outcome).apply(block).also { p ->
            val check = MobileWireFfi.validatePhoneClientFrame("resolve_request", p.toString())
            if (!check.valid) GoatCoreLog.w("resolve_request validation failed code=${check.errorCode ?: "unknown"} reason=${check.reason ?: ""}")
        }

    fun approval(threadId: String, requestId: String, decision: ProviderApprovalDecision): JSONObject = validated(
        threadId, requestId,
        when (decision) {
            ProviderApprovalDecision.ACCEPT -> "accept"
            ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
            ProviderApprovalDecision.DECLINE -> "decline"
            ProviderApprovalDecision.CANCEL -> "cancel"
        },
    )

    fun answers(threadId: String, requestId: String, answers: Map<String, List<String>>): JSONObject =
        validated(threadId, requestId, "answered") {
            put("answers", JSONObject().apply { answers.forEach { (q, v) -> put(q, JSONArray(v)) } })
        }

    fun dismiss(threadId: String, requestId: String): JSONObject = validated(threadId, requestId, "cancel")

    fun hasAttachments(attachments: Map<String, List<ComposerAttachment>>): Boolean = attachments.values.any { it.isNotEmpty() }
}
