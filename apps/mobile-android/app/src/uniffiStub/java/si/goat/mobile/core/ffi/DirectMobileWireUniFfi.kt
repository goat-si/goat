package si.goat.mobile.core.ffi

import si.goat.mobile.core.rpc.FeedReadReceiptRow
import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection.
 */
internal object DirectMobileWireUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    sealed interface ParseRemoteThreadIdResult {
        data class Resolved(val value: MobileWireFfi.ParsedRemoteThreadId?) : ParseRemoteThreadIdResult
        data object Unavailable : ParseRemoteThreadIdResult
    }

    sealed interface ResolveMachineRefResult {
        data class Resolved(val value: MobileWireFfi.WireMachineRef) : ResolveMachineRefResult
        data object Rejected : ResolveMachineRefResult
        data object Unavailable : ResolveMachineRefResult
    }

    sealed interface LatestReadRowResult {
        data class Resolved(val rowId: String?) : LatestReadRowResult
        data object Unavailable : LatestReadRowResult
    }

    fun isValidHostEnvironmentId(raw: String): Boolean? = null
    fun isValidPenNodeId(raw: String): Boolean? = null
    fun parseRemoteThreadId(threadId: String): ParseRemoteThreadIdResult = ParseRemoteThreadIdResult.Unavailable
    fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String? = null
    fun resolveMachineRef(
        targetEnvId: String,
        pairedHosts: List<MobileWireFfi.PairedHost>,
    ): ResolveMachineRefResult = ResolveMachineRefResult.Unavailable
    fun resolvePenRelays(
        relays: List<String>,
        directEndpoints: List<String>,
        defaultRelays: List<String>,
    ): List<String>? = null
    fun isAssistantMarkdownStream(streamKind: String?): Boolean? = null
    fun isNoReplySuppressed(text: String): Boolean? = null
    fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): LatestReadRowResult = LatestReadRowResult.Unavailable
    fun projectThreadCaughtUpJson(rawJson: String): String? = null
    fun projectBoardReadResultJson(rawJson: String): String? = null
    fun projectBoardUpdateJson(rawJson: String): String? = null
    fun validatePhoneClientFrame(method: String, paramsJson: String): MobileWireFfi.ContractValidation? = null
    fun projectThreadPageJson(rawPageJson: String, optionsJson: String? = null): String? = null
    fun buildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult = RustRoutedRpcResult.Unavailable
    fun buildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult = RustRoutedRpcResult.Unavailable
    fun checkRemoteCommandGate(
        method: String,
        paramsJson: String,
        machine: MobileWireFfi.WireMachineRef?,
        gateFlags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult = RustRemoteGateCheckResult.Unavailable
    fun parseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? = null
    fun methodSupportsRemoteMachine(method: String): Boolean? = null
    fun classifyClientFrameMachineSupport(method: String): String? = null
}
