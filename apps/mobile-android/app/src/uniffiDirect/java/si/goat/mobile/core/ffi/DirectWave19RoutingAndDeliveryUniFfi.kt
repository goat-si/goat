package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.CardIndexes
import expo.modules.goatpenrs.core.FfiHostFrameParseException
import expo.modules.goatpenrs.core.FfiMobileWireException
import expo.modules.goatpenrs.core.FfiRemoteCatalogException
import expo.modules.goatpenrs.core.FfiRoutedRpcException
import expo.modules.goatpenrs.core.FfiWireMachineRef
import expo.modules.goatpenrs.core.allSupportedRemoteCommandGateFlags as nativeAllSupportedRemoteCommandGateFlags
import expo.modules.goatpenrs.core.buildRoutedRpcEnvelope as nativeBuildRoutedRpcEnvelope
import expo.modules.goatpenrs.core.buildRoutedRpcEnvelopeWithGates as nativeBuildRoutedRpcEnvelopeWithGates
import expo.modules.goatpenrs.core.classifyInternalDelivery as nativeClassifyInternalDelivery
import expo.modules.goatpenrs.core.defaultRemoteCommandGateFlags as nativeDefaultRemoteCommandGateFlags
import expo.modules.goatpenrs.core.evaluateBotChatCleanView as nativeEvaluateBotChatCleanView
import expo.modules.goatpenrs.core.isHiddenInBotChat as nativeIsHiddenInBotChat
import expo.modules.goatpenrs.core.isSuppressedAssistantMessage as nativeIsSuppressedAssistantMessage
import expo.modules.goatpenrs.core.knownHostFrameWireTypes as nativeKnownHostFrameWireTypes
import expo.modules.goatpenrs.core.parseBoardWake as nativeParseBoardWake
import expo.modules.goatpenrs.core.parseGateScriptOutput as nativeParseGateScriptOutput
import expo.modules.goatpenrs.core.parsePrWatchWake as nativeParsePrWatchWake
import expo.modules.goatpenrs.core.parseRemoteReports as nativeParseRemoteReports
import expo.modules.goatpenrs.core.remoteCatalogHydrateReadPage as nativeRemoteCatalogHydrateReadPage
import expo.modules.goatpenrs.core.remoteCatalogHydrateReadPageIntoIndexes as nativeRemoteCatalogHydrateReadPageIntoIndexes
import expo.modules.goatpenrs.core.remoteCatalogLookupCardMetadata as nativeRemoteCatalogLookupCardMetadata
import expo.modules.goatpenrs.core.remoteCatalogMergeHydratedMetadata as nativeRemoteCatalogMergeHydratedMetadata
import expo.modules.goatpenrs.core.remoteCatalogParseCardMetadataJson as nativeRemoteCatalogParseCardMetadataJson
import expo.modules.goatpenrs.core.remoteCatalogParseHostStatusCapabilities as nativeRemoteCatalogParseHostStatusCapabilities
import expo.modules.goatpenrs.core.remoteCatalogPlanDirectPeerSubscriptions as nativeRemoteCatalogPlanDirectPeerSubscriptions
import expo.modules.goatpenrs.core.remoteCatalogPlanPeerSubscriptions as nativeRemoteCatalogPlanPeerSubscriptions
import expo.modules.goatpenrs.core.remoteCatalogSynthesizeShellCard as nativeRemoteCatalogSynthesizeShellCard
import expo.modules.goatpenrs.core.routeHostFrameJson as nativeRouteHostFrameJson
import expo.modules.goatpenrs.core.sanitizeAssistantReply as nativeSanitizeAssistantReply
import expo.modules.goatpenrs.core.sanitizeAssistantText as nativeSanitizeAssistantText
import expo.modules.goatpenrs.core.stripInternalEnvelope as nativeStripInternalEnvelope
import expo.modules.goatpenrs.core.wireBuildRoutedRpcEnvelope as nativeWireBuildRoutedRpcEnvelope
import expo.modules.goatpenrs.core.wireBuildRoutedRpcEnvelopeWithGates as nativeWireBuildRoutedRpcEnvelopeWithGates
import expo.modules.goatpenrs.core.wireCheckRemoteCommandGate as nativeWireCheckRemoteCommandGate
import expo.modules.goatpenrs.core.wireClassifyClientFrameMachineSupport as nativeWireClassifyClientFrameMachineSupport
import expo.modules.goatpenrs.core.wireMethodSupportsRemoteMachine as nativeWireMethodSupportsRemoteMachine
import expo.modules.goatpenrs.core.wireParseRemoteGateFlagsJson as nativeWireParseRemoteGateFlagsJson
import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for Wave 19-R:
 * - R-19A: remote command gates & canonical routed RPC envelopes (`rpc_ffi`, `mobile_wire_ffi`)
 * - R-19B: remote catalog lookup, `read_page` hydration & peer subscription planner (`remote_catalog_ffi`)
 * - R-19C: exhaustive 85-`HostFrame` router, internal delivery & Bot Chat D3 clean view (`internal_delivery_ffi`)
 */
internal object DirectWave19RoutingAndDeliveryUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    private val m = DirectWave19RoutingAndDeliveryMappers

    // ---- R-19A: Remote Command Gates & Routed RPC Envelopes ----

    fun defaultRemoteCommandGateFlags(): RustRemoteCommandGateFlags? =
        try { m.mapGateFlags(nativeDefaultRemoteCommandGateFlags()) } catch (_: LinkageError) { null }

    fun allSupportedRemoteCommandGateFlags(): RustRemoteCommandGateFlags? =
        try { m.mapGateFlags(nativeAllSupportedRemoteCommandGateFlags()) } catch (_: LinkageError) { null }

    fun buildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult =
        try {
            RustRoutedRpcResult.Ok(
                m.mapRoutedEnvelope(
                    nativeBuildRoutedRpcEnvelope(method, paramsJson, targetNodeId, transportEnvId, reqId, clientRequestId),
                ),
            )
        } catch (_: LinkageError) {
            RustRoutedRpcResult.Unavailable
        } catch (err: FfiRoutedRpcException) {
            m.mapRoutedRpcError(err)
        }

    fun buildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult =
        try {
            RustRoutedRpcResult.Ok(
                m.mapRoutedEnvelope(
                    nativeBuildRoutedRpcEnvelopeWithGates(
                        method, paramsJson, targetNodeId, targetMachineName, transportEnvId,
                        reqId, clientRequestId, gateFlags?.let(m::toFfiGateFlags),
                    ),
                ),
            )
        } catch (_: LinkageError) {
            RustRoutedRpcResult.Unavailable
        } catch (err: FfiRoutedRpcException) {
            m.mapRoutedRpcError(err)
        }

    fun wireBuildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult =
        try {
            RustRoutedRpcResult.Ok(
                m.mapRoutedEnvelope(
                    nativeWireBuildRoutedRpcEnvelope(method, paramsJson, targetNodeId, transportEnvId, reqId, clientRequestId),
                ),
            )
        } catch (_: LinkageError) {
            RustRoutedRpcResult.Unavailable
        } catch (err: FfiRoutedRpcException) {
            m.mapRoutedRpcError(err)
        }

    fun wireBuildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult =
        try {
            RustRoutedRpcResult.Ok(
                m.mapRoutedEnvelope(
                    nativeWireBuildRoutedRpcEnvelopeWithGates(
                        method, paramsJson, targetNodeId, targetMachineName, transportEnvId,
                        reqId, clientRequestId, gateFlags?.let(m::toFfiGateFlags),
                    ),
                ),
            )
        } catch (_: LinkageError) {
            RustRoutedRpcResult.Unavailable
        } catch (err: FfiRoutedRpcException) {
            m.mapRoutedRpcError(err)
        }

    fun wireCheckRemoteCommandGate(
        method: String,
        paramsJson: String,
        machine: MobileWireFfi.WireMachineRef?,
        gateFlags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult =
        try {
            val block = nativeWireCheckRemoteCommandGate(
                method = method,
                paramsJson = paramsJson,
                machine = machine?.let { FfiWireMachineRef(it.nodeId, it.name) },
                gateFlags = m.toFfiGateFlags(gateFlags),
            )
            if (block == null) RustRemoteGateCheckResult.Allowed
            else RustRemoteGateCheckResult.Blocked(m.mapCommandBlock(block))
        } catch (_: LinkageError) {
            RustRemoteGateCheckResult.Unavailable
        } catch (err: FfiMobileWireException) {
            RustRemoteGateCheckResult.Rejected(err.message ?: "remote gate check rejected")
        }

    fun wireParseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? =
        try {
            m.mapGateFlags(nativeWireParseRemoteGateFlagsJson(hostStatusJson))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiMobileWireException) {
            null
        }

    fun wireMethodSupportsRemoteMachine(method: String): Boolean? =
        try { nativeWireMethodSupportsRemoteMachine(method) } catch (_: LinkageError) { null }

    fun wireClassifyClientFrameMachineSupport(method: String): String? =
        try { nativeWireClassifyClientFrameMachineSupport(method) } catch (_: LinkageError) { null }

    // ---- R-19B: Remote Catalog, read_page Hydration & Peer Subscription Planner ----

    fun remoteCatalogLookupCardMetadata(
        rawCardIndexes: Any?,
        nodeId: String?,
        rawThreadId: String,
        transportEnvironmentId: String?,
        machineNamesJson: String?,
    ): RustResolvedCardMetadata? {
        val indexes = rawCardIndexes as? CardIndexes ?: return null
        return try {
            nativeRemoteCatalogLookupCardMetadata(indexes, nodeId, rawThreadId, transportEnvironmentId, machineNamesJson)
                ?.let(m::mapResolvedCard)
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }
    }

    fun remoteCatalogParseCardMetadataJson(
        cardJson: String,
        fallbackNodeId: String?,
        transportEnvironmentId: String?,
        cardSeq: Long,
        updatedAtMs: Long,
        machineNamesJson: String?,
    ): RustResolvedCardMetadata? =
        try {
            nativeRemoteCatalogParseCardMetadataJson(
                cardJson = cardJson,
                fallbackNodeId = fallbackNodeId,
                transportEnvironmentId = transportEnvironmentId,
                cardSeq = cardSeq.coerceAtLeast(0L).toULong(),
                updatedAtMs = updatedAtMs,
                machineNamesJson = machineNamesJson,
            )?.let(m::mapResolvedCard)
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }

    fun remoteCatalogHydrateReadPage(
        readPageJson: String,
        requestedNodeId: String?,
        requestedThreadId: String,
        existingCard: RustResolvedCardMetadata?,
        machineNamesJson: String?,
    ): RustHydratedThreadMetadata? =
        try {
            m.mapHydratedMetadata(
                nativeRemoteCatalogHydrateReadPage(
                    readPageJson = readPageJson,
                    requestedNodeId = requestedNodeId,
                    requestedThreadId = requestedThreadId,
                    existingCard = existingCard?.let(m::toFfiResolvedCard),
                    machineNamesJson = machineNamesJson,
                ),
            )
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }

    fun remoteCatalogHydrateReadPageIntoIndexes(
        rawCardIndexes: Any?,
        readPageJson: String,
        requestedNodeId: String?,
        requestedThreadId: String,
        transportEnvironmentId: String?,
        machineNamesJson: String?,
        updatedAtMs: Long,
    ): RustHydratedThreadMetadata? {
        val indexes = rawCardIndexes as? CardIndexes ?: return null
        return try {
            m.mapHydratedMetadata(
                nativeRemoteCatalogHydrateReadPageIntoIndexes(
                    indexes = indexes,
                    readPageJson = readPageJson,
                    requestedNodeId = requestedNodeId,
                    requestedThreadId = requestedThreadId,
                    transportEnvironmentId = transportEnvironmentId,
                    machineNamesJson = machineNamesJson,
                    updatedAtMs = updatedAtMs,
                ),
            )
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }
    }

    fun remoteCatalogMergeHydratedMetadata(
        current: RustHydratedThreadMetadata,
        incoming: RustHydratedThreadMetadata,
    ): RustHydratedThreadMetadata? =
        try {
            m.mapHydratedMetadata(
                nativeRemoteCatalogMergeHydratedMetadata(
                    m.toFfiHydratedMetadata(current),
                    m.toFfiHydratedMetadata(incoming),
                ),
            )
        } catch (_: LinkageError) {
            null
        }

    fun remoteCatalogSynthesizeShellCard(
        hydrated: RustHydratedThreadMetadata,
        updatedAtMs: Long,
    ): RustShellCardV3Record? =
        try {
            nativeRemoteCatalogSynthesizeShellCard(m.toFfiHydratedMetadata(hydrated), updatedAtMs)
                ?.let(m::mapShellCardRecord)
        } catch (_: LinkageError) {
            null
        }

    fun remoteCatalogParseHostStatusCapabilities(hostStatusJson: String): RustRemoteSubscriptionCapabilities? =
        try {
            m.mapCapabilities(nativeRemoteCatalogParseHostStatusCapabilities(hostStatusJson))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }

    fun remoteCatalogPlanPeerSubscriptions(
        transportEnvironmentId: String,
        peers: List<RustRemoteFleetPeerInput>,
        capabilities: RustRemoteSubscriptionCapabilities,
        requestedTopics: List<RustRemoteSubscriptionTopic>,
        activeSubscriptions: List<RustActiveRemoteSubscription>,
        transportMode: RustRemoteSubscriptionTransportMode,
    ): RustRemoteSubscriptionPlan? =
        try {
            m.mapSubscriptionPlan(
                nativeRemoteCatalogPlanPeerSubscriptions(
                    transportEnvironmentId = transportEnvironmentId,
                    peers = peers.map(m::toFfiPeer),
                    capabilities = m.toFfiCapabilities(capabilities),
                    requestedTopics = requestedTopics.map(m::toFfiTopic),
                    activeSubscriptions = activeSubscriptions.map(m::toFfiActiveSub),
                    transportMode = m.toFfiTransportMode(transportMode),
                ),
            )
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }

    fun remoteCatalogPlanDirectPeerSubscriptions(
        peerNodeId: String,
        displayName: String,
        requestedTopics: List<RustRemoteSubscriptionTopic>,
    ): List<RustPlannedRemoteSubscriptionFrame>? =
        try {
            nativeRemoteCatalogPlanDirectPeerSubscriptions(
                peerNodeId = peerNodeId,
                displayName = displayName,
                requestedTopics = requestedTopics.map(m::toFfiTopic),
            ).map { f ->
                RustPlannedRemoteSubscriptionFrame(f.nodeId, f.displayName, m.mapTopic(f.topic), f.frameType, f.subId, f.wireJson)
            }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiRemoteCatalogException) {
            null
        }

    // ---- R-19C: 85-HostFrame Router, Internal Delivery & Bot Chat D3 Clean View ----

    fun routeHostFrameJson(rawJson: String): RustNormalizedHostFrame? =
        try {
            m.mapHostFrame(nativeRouteHostFrameJson(rawJson))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiHostFrameParseException) {
            null
        }

    fun knownHostFrameWireTypes(): List<String>? =
        try { nativeKnownHostFrameWireTypes() } catch (_: LinkageError) { null }

    fun classifyInternalDelivery(input: RustInternalDeliveryInput): RustInternalDeliveryClassification? =
        try {
            nativeClassifyInternalDelivery(m.toFfiDeliveryInput(input))?.let(m::mapDeliveryClassification)
        } catch (_: LinkageError) {
            null
        }

    fun stripInternalEnvelope(text: String): RustStrippedInternalEnvelope? =
        try { m.mapStrippedEnvelope(nativeStripInternalEnvelope(text)) } catch (_: LinkageError) { null }

    fun parseRemoteReports(text: String): RustRemoteReportsMessage? =
        try { nativeParseRemoteReports(text)?.let(m::mapRemoteReports) } catch (_: LinkageError) { null }

    fun parsePrWatchWake(text: String): RustPrWatchWake? =
        try { nativeParsePrWatchWake(text)?.let(m::mapPrWatchWake) } catch (_: LinkageError) { null }

    fun parseBoardWake(text: String): RustBoardWakeInfo? =
        try { nativeParseBoardWake(text)?.let(m::mapBoardWake) } catch (_: LinkageError) { null }

    fun parseGateScriptOutput(text: String): RustGateScriptOutputFrame? =
        try { nativeParseGateScriptOutput(text)?.let(m::mapGateScriptOutput) } catch (_: LinkageError) { null }

    fun sanitizeAssistantText(text: String, assumeProtocolContext: Boolean): String? =
        try { nativeSanitizeAssistantText(text, assumeProtocolContext) } catch (_: LinkageError) { null }

    fun isSuppressedAssistantMessage(text: String, streaming: Boolean): Boolean? =
        try { nativeIsSuppressedAssistantMessage(text, streaming) } catch (_: LinkageError) { null }

    fun sanitizeAssistantReply(text: String, streaming: Boolean): String? =
        try { nativeSanitizeAssistantReply(text, streaming) } catch (_: LinkageError) { null }

    fun isHiddenInBotChat(input: RustInternalDeliveryInput): Boolean? =
        try { nativeIsHiddenInBotChat(m.toFfiDeliveryInput(input)) } catch (_: LinkageError) { null }

    fun evaluateBotChatCleanView(input: RustBotChatCleanViewInput): RustBotChatCleanViewDecision? =
        try {
            m.mapCleanViewDecision(nativeEvaluateBotChatCleanView(m.toFfiCleanViewInput(input)))
        } catch (_: LinkageError) {
            null
        }
}
