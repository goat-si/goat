package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiFeedReadReceiptRow
import expo.modules.goatpenrs.core.FfiFeedRowDeliveryState
import expo.modules.goatpenrs.core.FfiMobileWireException
import expo.modules.goatpenrs.core.FfiWirePairedHost
import expo.modules.goatpenrs.core.isNoReplySuppressed as nativeIsNoReplySuppressed
import expo.modules.goatpenrs.core.resolveLatestReadUserRowId as nativeResolveLatestReadUserRowId
import expo.modules.goatpenrs.core.wireEncodeRemoteThreadId as nativeWireEncodeRemoteThreadId
import expo.modules.goatpenrs.core.wireIsAssistantMarkdownStream as nativeWireIsAssistantMarkdownStream
import expo.modules.goatpenrs.core.wireIsValidHostEnvironmentId as nativeWireIsValidHostEnvironmentId
import expo.modules.goatpenrs.core.wireIsValidPenNodeId as nativeWireIsValidPenNodeId
import expo.modules.goatpenrs.core.wireParseRemoteThreadId as nativeWireParseRemoteThreadId
import expo.modules.goatpenrs.core.wireProjectBoardReadResultJson as nativeWireProjectBoardReadResultJson
import expo.modules.goatpenrs.core.wireProjectBoardUpdateJson as nativeWireProjectBoardUpdateJson
import expo.modules.goatpenrs.core.wireProjectThreadCaughtUpJson as nativeWireProjectThreadCaughtUpJson
import expo.modules.goatpenrs.core.wireProjectThreadPageJson as nativeWireProjectThreadPageJson
import expo.modules.goatpenrs.core.wireResolveMachineRef as nativeWireResolveMachineRef
import expo.modules.goatpenrs.core.wireResolvePenRelays as nativeWireResolvePenRelays
import expo.modules.goatpenrs.core.wireValidatePhoneClientFrame as nativeWireValidatePhoneClientFrame
import si.goat.mobile.core.rpc.FeedReadReceiptRow
import si.goat.mobile.core.rpc.FeedRowDeliveryState
import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for `mobile_wire_ffi`
 * and `mobile_ui_contracts_ffi` feed helpers backing [MobileWireFfi].
 */
internal object DirectMobileWireUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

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

    fun isValidHostEnvironmentId(raw: String): Boolean? =
        try { nativeWireIsValidHostEnvironmentId(raw) } catch (_: LinkageError) { null }

    fun isValidPenNodeId(raw: String): Boolean? =
        try { nativeWireIsValidPenNodeId(raw) } catch (_: LinkageError) { null }

    fun parseRemoteThreadId(threadId: String): ParseRemoteThreadIdResult =
        try {
            val raw = nativeWireParseRemoteThreadId(threadId)
            ParseRemoteThreadIdResult.Resolved(
                raw?.let { MobileWireFfi.ParsedRemoteThreadId(it.machineNodeId, it.rawThreadId) },
            )
        } catch (_: LinkageError) {
            ParseRemoteThreadIdResult.Unavailable
        }

    fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String? =
        try {
            nativeWireEncodeRemoteThreadId(nodeId, rawThreadId).takeIf { it.isNotEmpty() }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiMobileWireException) {
            null
        }

    fun resolveMachineRef(
        targetEnvId: String,
        pairedHosts: List<MobileWireFfi.PairedHost>,
    ): ResolveMachineRefResult =
        try {
            val ffiHosts = pairedHosts.map { h ->
                FfiWirePairedHost(
                    environmentId = h.environmentId,
                    penNodeId = h.penNodeId,
                    displayName = h.displayName,
                )
            }
            val raw = nativeWireResolveMachineRef(targetEnvId, ffiHosts)
            if (raw.nodeId.isNotEmpty()) {
                ResolveMachineRefResult.Resolved(
                    MobileWireFfi.WireMachineRef(raw.nodeId, raw.name.ifEmpty { raw.nodeId }),
                )
            } else {
                ResolveMachineRefResult.Rejected
            }
        } catch (_: LinkageError) {
            ResolveMachineRefResult.Unavailable
        } catch (_: FfiMobileWireException) {
            // Explicit Rust RoutingError::ConflatedPenNodeId / InvalidHostEnvironmentId fails closed.
            ResolveMachineRefResult.Rejected
        }

    fun resolvePenRelays(
        relays: List<String>,
        directEndpoints: List<String>,
        defaultRelays: List<String>,
    ): List<String>? =
        try {
            nativeWireResolvePenRelays(relays, directEndpoints, defaultRelays)
        } catch (_: LinkageError) {
            null
        }

    fun isAssistantMarkdownStream(streamKind: String?): Boolean? =
        try { nativeWireIsAssistantMarkdownStream(streamKind) } catch (_: LinkageError) { null }

    fun isNoReplySuppressed(text: String): Boolean? =
        try { nativeIsNoReplySuppressed(text) } catch (_: LinkageError) { null }

    fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): LatestReadRowResult =
        try {
            val ffiRows = rows.map { r ->
                val state = when (r.delivery) {
                    FeedRowDeliveryState.QUEUED -> FfiFeedRowDeliveryState.QUEUED
                    FeedRowDeliveryState.SENDING -> FfiFeedRowDeliveryState.SENDING
                    FeedRowDeliveryState.SENT -> FfiFeedRowDeliveryState.SENT
                    FeedRowDeliveryState.DELIVERED -> FfiFeedRowDeliveryState.DELIVERED
                    FeedRowDeliveryState.READ -> FfiFeedRowDeliveryState.READ
                    FeedRowDeliveryState.FAILED -> FfiFeedRowDeliveryState.FAILED
                }
                FfiFeedReadReceiptRow(id = r.id, isUser = r.isUser, delivery = state)
            }
            LatestReadRowResult.Resolved(nativeResolveLatestReadUserRowId(ffiRows))
        } catch (_: LinkageError) {
            LatestReadRowResult.Unavailable
        }

    fun projectThreadCaughtUpJson(rawJson: String): String? =
        try {
            nativeWireProjectThreadCaughtUpJson(rawJson).takeIf { it.isNotBlank() }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiMobileWireException) {
            null
        }

    fun projectBoardReadResultJson(rawJson: String): String? =
        try {
            nativeWireProjectBoardReadResultJson(rawJson).takeIf { it.isNotBlank() }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiMobileWireException) {
            null
        }

    fun projectBoardUpdateJson(rawJson: String): String? =
        try {
            nativeWireProjectBoardUpdateJson(rawJson).takeIf { it.isNotBlank() }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiMobileWireException) {
            null
        }

    fun validatePhoneClientFrame(method: String, paramsJson: String): MobileWireFfi.ContractValidation? =
        try {
            val raw = nativeWireValidatePhoneClientFrame(method, paramsJson)
            MobileWireFfi.ContractValidation(
                valid = raw.valid,
                errorCode = raw.errorCode,
                reason = raw.reason,
            )
        } catch (_: LinkageError) {
            null
        }

    // ---- Wave 17-C & Wave 19-A additions ----

    fun projectThreadPageJson(rawPageJson: String, optionsJson: String? = null): String? =
        try {
            nativeWireProjectThreadPageJson(rawPageJson, optionsJson).takeIf { it.isNotBlank() }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiMobileWireException) {
            null
        }

    fun buildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult = DirectWave19RoutingAndDeliveryUniFfi.wireBuildRoutedRpcEnvelope(
        method, paramsJson, targetNodeId, transportEnvId, reqId, clientRequestId,
    )

    fun buildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult = DirectWave19RoutingAndDeliveryUniFfi.wireBuildRoutedRpcEnvelopeWithGates(
        method, paramsJson, targetNodeId, targetMachineName, transportEnvId, reqId, clientRequestId, gateFlags,
    )

    fun checkRemoteCommandGate(
        method: String,
        paramsJson: String,
        machine: MobileWireFfi.WireMachineRef?,
        gateFlags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult =
        DirectWave19RoutingAndDeliveryUniFfi.wireCheckRemoteCommandGate(method, paramsJson, machine, gateFlags)

    fun parseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? =
        DirectWave19RoutingAndDeliveryUniFfi.wireParseRemoteGateFlagsJson(hostStatusJson)

    fun methodSupportsRemoteMachine(method: String): Boolean? =
        DirectWave19RoutingAndDeliveryUniFfi.wireMethodSupportsRemoteMachine(method)

    fun classifyClientFrameMachineSupport(method: String): String? =
        DirectWave19RoutingAndDeliveryUniFfi.wireClassifyClientFrameMachineSupport(method)
}
