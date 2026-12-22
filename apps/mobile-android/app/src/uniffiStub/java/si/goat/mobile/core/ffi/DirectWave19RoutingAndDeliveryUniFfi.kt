package si.goat.mobile.core.ffi

import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectWave19RoutingAndDeliveryUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun defaultRemoteCommandGateFlags(): RustRemoteCommandGateFlags? = null
    fun allSupportedRemoteCommandGateFlags(): RustRemoteCommandGateFlags? = null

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

    fun wireBuildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult = RustRoutedRpcResult.Unavailable

    fun wireBuildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult = RustRoutedRpcResult.Unavailable

    fun wireCheckRemoteCommandGate(
        method: String,
        paramsJson: String,
        machine: MobileWireFfi.WireMachineRef?,
        gateFlags: RustRemoteCommandGateFlags,
    ): RustRemoteGateCheckResult = RustRemoteGateCheckResult.Unavailable

    fun wireParseRemoteGateFlagsJson(hostStatusJson: String): RustRemoteCommandGateFlags? = null
    fun wireMethodSupportsRemoteMachine(method: String): Boolean? = null
    fun wireClassifyClientFrameMachineSupport(method: String): String? = null

    fun remoteCatalogLookupCardMetadata(
        rawCardIndexes: Any?,
        nodeId: String?,
        rawThreadId: String,
        transportEnvironmentId: String?,
        machineNamesJson: String?,
    ): RustResolvedCardMetadata? = null

    fun remoteCatalogParseCardMetadataJson(
        cardJson: String,
        fallbackNodeId: String?,
        transportEnvironmentId: String?,
        cardSeq: Long,
        updatedAtMs: Long,
        machineNamesJson: String?,
    ): RustResolvedCardMetadata? = null

    fun remoteCatalogHydrateReadPage(
        readPageJson: String,
        requestedNodeId: String?,
        requestedThreadId: String,
        existingCard: RustResolvedCardMetadata?,
        machineNamesJson: String?,
    ): RustHydratedThreadMetadata? = null

    fun remoteCatalogHydrateReadPageIntoIndexes(
        rawCardIndexes: Any?,
        readPageJson: String,
        requestedNodeId: String?,
        requestedThreadId: String,
        transportEnvironmentId: String?,
        machineNamesJson: String?,
        updatedAtMs: Long,
    ): RustHydratedThreadMetadata? = null

    fun remoteCatalogMergeHydratedMetadata(
        current: RustHydratedThreadMetadata,
        incoming: RustHydratedThreadMetadata,
    ): RustHydratedThreadMetadata? = null

    fun remoteCatalogSynthesizeShellCard(
        hydrated: RustHydratedThreadMetadata,
        updatedAtMs: Long,
    ): RustShellCardV3Record? = null

    fun remoteCatalogParseHostStatusCapabilities(hostStatusJson: String): RustRemoteSubscriptionCapabilities? = null

    fun remoteCatalogPlanPeerSubscriptions(
        transportEnvironmentId: String,
        peers: List<RustRemoteFleetPeerInput>,
        capabilities: RustRemoteSubscriptionCapabilities,
        requestedTopics: List<RustRemoteSubscriptionTopic>,
        activeSubscriptions: List<RustActiveRemoteSubscription>,
        transportMode: RustRemoteSubscriptionTransportMode,
    ): RustRemoteSubscriptionPlan? = null

    fun remoteCatalogPlanDirectPeerSubscriptions(
        peerNodeId: String,
        displayName: String,
        requestedTopics: List<RustRemoteSubscriptionTopic>,
    ): List<RustPlannedRemoteSubscriptionFrame>? = null

    fun routeHostFrameJson(rawJson: String): RustNormalizedHostFrame? = null
    fun knownHostFrameWireTypes(): List<String>? = null
    fun classifyInternalDelivery(input: RustInternalDeliveryInput): RustInternalDeliveryClassification? = null
    fun stripInternalEnvelope(text: String): RustStrippedInternalEnvelope? = null
    fun parseRemoteReports(text: String): RustRemoteReportsMessage? = null
    fun parsePrWatchWake(text: String): RustPrWatchWake? = null
    fun parseBoardWake(text: String): RustBoardWakeInfo? = null
    fun parseGateScriptOutput(text: String): RustGateScriptOutputFrame? = null
    fun sanitizeAssistantText(text: String, assumeProtocolContext: Boolean): String? = null
    fun isSuppressedAssistantMessage(text: String, streaming: Boolean): Boolean? = null
    fun sanitizeAssistantReply(text: String, streaming: Boolean): String? = null
    fun isHiddenInBotChat(input: RustInternalDeliveryInput): Boolean? = null
    fun evaluateBotChatCleanView(input: RustBotChatCleanViewInput): RustBotChatCleanViewDecision? = null
}
