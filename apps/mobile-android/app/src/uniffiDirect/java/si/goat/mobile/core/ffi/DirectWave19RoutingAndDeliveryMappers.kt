package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiActiveRemoteSubscription
import expo.modules.goatpenrs.core.FfiBoardWakeInfo
import expo.modules.goatpenrs.core.FfiBotChatCleanViewDecision
import expo.modules.goatpenrs.core.FfiBotChatCleanViewInput
import expo.modules.goatpenrs.core.FfiBotChatItemKind
import expo.modules.goatpenrs.core.FfiBotChatSuppressionReason
import expo.modules.goatpenrs.core.FfiCardModelOption
import expo.modules.goatpenrs.core.FfiGateScriptOutputFrame
import expo.modules.goatpenrs.core.FfiHydratedThreadMetadata
import expo.modules.goatpenrs.core.FfiInternalDeliveryClassification
import expo.modules.goatpenrs.core.FfiInternalDeliveryInput
import expo.modules.goatpenrs.core.FfiInternalDeliveryKind
import expo.modules.goatpenrs.core.FfiNormalizedHostFrame
import expo.modules.goatpenrs.core.FfiPrWatchDetail
import expo.modules.goatpenrs.core.FfiPrWatchEvent
import expo.modules.goatpenrs.core.FfiPrWatchItem
import expo.modules.goatpenrs.core.FfiPrWatchStatus
import expo.modules.goatpenrs.core.FfiPrWatchWake
import expo.modules.goatpenrs.core.FfiRemoteCommandBlock
import expo.modules.goatpenrs.core.FfiRemoteCommandGateFlags
import expo.modules.goatpenrs.core.FfiRemoteFleetPeerInput
import expo.modules.goatpenrs.core.FfiRemotePeerReachability
import expo.modules.goatpenrs.core.FfiRemoteReport
import expo.modules.goatpenrs.core.FfiRemoteReportStatus
import expo.modules.goatpenrs.core.FfiRemoteReportsMessage
import expo.modules.goatpenrs.core.FfiRemoteSubscriptionCapabilities
import expo.modules.goatpenrs.core.FfiRemoteSubscriptionPlan
import expo.modules.goatpenrs.core.FfiRemoteSubscriptionSkipReason
import expo.modules.goatpenrs.core.FfiRemoteSubscriptionTopic
import expo.modules.goatpenrs.core.FfiRemoteSubscriptionTransportMode
import expo.modules.goatpenrs.core.FfiResolvedCardMetadata
import expo.modules.goatpenrs.core.FfiRoutedRpcEnvelope
import expo.modules.goatpenrs.core.FfiRoutedRpcException
import expo.modules.goatpenrs.core.FfiShellCardRecord
import expo.modules.goatpenrs.core.FfiStrippedInternalEnvelope
import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Compile-time mappers for Wave 19-R R-19A / R-19B / R-19C UniFFI records and enums.
 */
internal object DirectWave19RoutingAndDeliveryMappers {
    fun toFfiGateFlags(v: RustRemoteCommandGateFlags): FfiRemoteCommandGateFlags = FfiRemoteCommandGateFlags(
        remotePanels = v.remotePanels,
        remoteSettings = v.remoteSettings,
        remoteStorageSupported = v.remoteStorageSupported,
        remoteProviderSetup = v.remoteProviderSetup,
        remoteProviderFlowsSupported = v.remoteProviderFlowsSupported,
        remoteMcpEdit = v.remoteMcpEdit,
        remoteSourceControl = v.remoteSourceControl,
        remoteComputerUse = v.remoteComputerUse,
        remoteDevices = v.remoteDevices,
        remoteSecrets = v.remoteSecrets,
        remoteMemory = v.remoteMemory,
        remoteFleetRouting = v.remoteFleetRouting,
        remoteBots = v.remoteBots,
        remoteSkillsMcp = v.remoteSkillsMcp,
        remoteConversationBranching = v.remoteConversationBranching,
        multiAccountSettingsSupported = v.multiAccountSettingsSupported,
    )

    fun mapGateFlags(v: FfiRemoteCommandGateFlags): RustRemoteCommandGateFlags = RustRemoteCommandGateFlags(
        remotePanels = v.remotePanels,
        remoteSettings = v.remoteSettings,
        remoteStorageSupported = v.remoteStorageSupported,
        remoteProviderSetup = v.remoteProviderSetup,
        remoteProviderFlowsSupported = v.remoteProviderFlowsSupported,
        remoteMcpEdit = v.remoteMcpEdit,
        remoteSourceControl = v.remoteSourceControl,
        remoteComputerUse = v.remoteComputerUse,
        remoteDevices = v.remoteDevices,
        remoteSecrets = v.remoteSecrets,
        remoteMemory = v.remoteMemory,
        remoteFleetRouting = v.remoteFleetRouting,
        remoteBots = v.remoteBots,
        remoteSkillsMcp = v.remoteSkillsMcp,
        remoteConversationBranching = v.remoteConversationBranching,
        multiAccountSettingsSupported = v.multiAccountSettingsSupported,
    )

    fun mapCommandBlock(v: FfiRemoteCommandBlock): RustRemoteCommandBlock = RustRemoteCommandBlock(
        category = v.category,
        code = v.code,
        reason = v.reason,
        detailMessage = v.detailMessage,
        retryable = v.retryable,
    )

    fun mapRoutedEnvelope(v: FfiRoutedRpcEnvelope): RustRoutedRpcEnvelope = RustRoutedRpcEnvelope(
        method = v.method,
        targetNodeId = v.targetNodeId,
        transportEnvId = v.transportEnvId,
        isRemote = v.isRemote,
        injectedMachine = v.injectedMachine?.let { MobileWireFfi.WireMachineRef(it.nodeId, it.name) },
        wireHeaderKind = v.wireHeaderKind,
        payloadJson = v.payloadJson,
    )

    fun mapRoutedRpcError(err: FfiRoutedRpcException): RustRoutedRpcResult.Rejected = when (err) {
        is FfiRoutedRpcException.RemoteCapabilityBlocked ->
            RustRoutedRpcResult.Rejected(code = err.code, reason = err.detail)
        else ->
            RustRoutedRpcResult.Rejected(
                code = err::class.simpleName ?: "routed_rpc_rejected",
                reason = err.message ?: "routed RPC rejected",
            )
    }

    fun mapResolvedCard(v: FfiResolvedCardMetadata): RustResolvedCardMetadata = RustResolvedCardMetadata(
        nodeId = v.nodeId,
        rawThreadId = v.rawThreadId,
        title = v.title,
        machineDisplayName = v.machineDisplayName,
        projectId = v.projectId,
        parentThreadId = v.parentThreadId,
        workspaceCwd = v.workspaceCwd,
        workspaceRoot = v.workspaceRoot,
        worktreePath = v.worktreePath,
        branch = v.branch,
        providerInstanceId = v.providerInstanceId,
        modelId = v.modelId,
        modelOptions = v.modelOptions.map { RustCardModelOption(it.id, it.value, it.isBool) },
        interactionMode = v.interactionMode,
        runtimeMode = v.runtimeMode,
        isRelayed = v.isRelayed,
        isSynthetic = v.isSynthetic,
        transportEnvironmentId = v.transportEnvironmentId,
        appliedSeq = v.appliedSeq?.toLong(),
        cardSeq = v.cardSeq.toLong(),
        updatedAtMs = v.updatedAtMs,
    )

    fun toFfiResolvedCard(v: RustResolvedCardMetadata): FfiResolvedCardMetadata = FfiResolvedCardMetadata(
        nodeId = v.nodeId,
        rawThreadId = v.rawThreadId,
        title = v.title,
        machineDisplayName = v.machineDisplayName,
        projectId = v.projectId,
        parentThreadId = v.parentThreadId,
        workspaceCwd = v.workspaceCwd,
        workspaceRoot = v.workspaceRoot,
        worktreePath = v.worktreePath,
        branch = v.branch,
        providerInstanceId = v.providerInstanceId,
        modelId = v.modelId,
        modelOptions = v.modelOptions.map { FfiCardModelOption(it.id, it.value, it.isBool) },
        interactionMode = v.interactionMode,
        runtimeMode = v.runtimeMode,
        isRelayed = v.isRelayed,
        isSynthetic = v.isSynthetic,
        transportEnvironmentId = v.transportEnvironmentId,
        appliedSeq = v.appliedSeq?.coerceAtLeast(0L)?.toULong(),
        cardSeq = v.cardSeq.coerceAtLeast(0L).toULong(),
        updatedAtMs = v.updatedAtMs,
    )

    fun mapHydratedMetadata(v: FfiHydratedThreadMetadata): RustHydratedThreadMetadata = RustHydratedThreadMetadata(
        machineNodeId = v.machineNodeId,
        machineDisplayName = v.machineDisplayName,
        rawThreadId = v.rawThreadId,
        title = v.title,
        projectId = v.projectId,
        parentThreadId = v.parentThreadId,
        workspaceCwd = v.workspaceCwd,
        workspaceRoot = v.workspaceRoot,
        worktreePath = v.worktreePath,
        branch = v.branch,
        providerInstanceId = v.providerInstanceId,
        modelId = v.modelId,
        modelOptions = v.modelOptions.map { RustCardModelOption(it.id, it.value, it.isBool) },
        interactionMode = v.interactionMode,
        runtimeMode = v.runtimeMode,
        titleSeq = v.titleSeq?.toLong(),
        engineSeq = v.engineSeq?.toLong(),
        modeSeq = v.modeSeq?.toLong(),
        workspaceSeq = v.workspaceSeq?.toLong(),
        highestLineSeq = v.highestLineSeq?.toLong(),
        hydratedFromReadPage = v.hydratedFromReadPage,
        hasAuthoritativeCard = v.hasAuthoritativeCard,
    )

    fun toFfiHydratedMetadata(v: RustHydratedThreadMetadata): FfiHydratedThreadMetadata = FfiHydratedThreadMetadata(
        machineNodeId = v.machineNodeId,
        machineDisplayName = v.machineDisplayName,
        rawThreadId = v.rawThreadId,
        title = v.title,
        projectId = v.projectId,
        parentThreadId = v.parentThreadId,
        workspaceCwd = v.workspaceCwd,
        workspaceRoot = v.workspaceRoot,
        worktreePath = v.worktreePath,
        branch = v.branch,
        providerInstanceId = v.providerInstanceId,
        modelId = v.modelId,
        modelOptions = v.modelOptions.map { FfiCardModelOption(it.id, it.value, it.isBool) },
        interactionMode = v.interactionMode,
        runtimeMode = v.runtimeMode,
        titleSeq = v.titleSeq?.coerceAtLeast(0L)?.toULong(),
        engineSeq = v.engineSeq?.coerceAtLeast(0L)?.toULong(),
        modeSeq = v.modeSeq?.coerceAtLeast(0L)?.toULong(),
        workspaceSeq = v.workspaceSeq?.coerceAtLeast(0L)?.toULong(),
        highestLineSeq = v.highestLineSeq?.coerceAtLeast(0L)?.toULong(),
        hydratedFromReadPage = v.hydratedFromReadPage,
        hasAuthoritativeCard = v.hasAuthoritativeCard,
    )

    fun mapShellCardRecord(v: FfiShellCardRecord): RustShellCardV3Record = RustShellCardV3Record(
        machineId = v.machineId,
        threadId = v.threadId,
        projectId = v.projectId,
        parentThreadId = v.parentThreadId,
        title = v.title,
        status = v.status,
        running = v.running,
        needsYou = v.needsYou,
        archived = v.archived,
        updatedAtMs = v.updatedAtMs,
        cardSeq = v.cardSeq.toLong(),
        payload = v.payload,
        launcherKey = v.launcherKey,
        isRoot = v.isRoot,
        priorityFlags = v.priorityFlags.toInt(),
    )

    fun toFfiTopic(v: RustRemoteSubscriptionTopic): FfiRemoteSubscriptionTopic =
        FfiRemoteSubscriptionTopic.valueOf(v.name)

    fun mapTopic(v: FfiRemoteSubscriptionTopic): RustRemoteSubscriptionTopic =
        RustRemoteSubscriptionTopic.valueOf(v.name)

    fun toFfiCapabilities(v: RustRemoteSubscriptionCapabilities): FfiRemoteSubscriptionCapabilities =
        FfiRemoteSubscriptionCapabilities(v.remoteSettings, v.remoteArtifacts, v.remoteMemory, v.remoteProjects)

    fun mapCapabilities(v: FfiRemoteSubscriptionCapabilities): RustRemoteSubscriptionCapabilities =
        RustRemoteSubscriptionCapabilities(v.remoteSettings, v.remoteArtifacts, v.remoteMemory, v.remoteProjects)

    fun toFfiPeer(v: RustRemoteFleetPeerInput): FfiRemoteFleetPeerInput = FfiRemoteFleetPeerInput(
        nodeId = v.nodeId,
        displayName = v.displayName,
        enabled = v.enabled,
        reachability = FfiRemotePeerReachability.valueOf(v.reachability.name),
        isHub = v.isHub,
    )

    fun toFfiActiveSub(v: RustActiveRemoteSubscription): FfiActiveRemoteSubscription =
        FfiActiveRemoteSubscription(v.nodeId, toFfiTopic(v.topic), v.subId)

    fun toFfiTransportMode(v: RustRemoteSubscriptionTransportMode): FfiRemoteSubscriptionTransportMode =
        FfiRemoteSubscriptionTransportMode.valueOf(v.name)

    fun mapSubscriptionPlan(v: FfiRemoteSubscriptionPlan): RustRemoteSubscriptionPlan = RustRemoteSubscriptionPlan(
        subscribe = v.subscribe.map { f ->
            RustPlannedRemoteSubscriptionFrame(f.nodeId, f.displayName, mapTopic(f.topic), f.frameType, f.subId, f.wireJson)
        },
        unsubscribe = v.unsubscribe.map { u ->
            RustPlannedRemoteUnsubscribeFrame(u.nodeId, mapTopic(u.topic), u.subId, u.wireJson)
        },
        skipped = v.skipped.map { s ->
            RustSkippedRemoteSubscription(
                nodeId = s.nodeId,
                topic = s.topic?.let(::mapTopic),
                reason = RustRemoteSubscriptionSkipReason.valueOf(s.reason.name),
            )
        },
    )

    fun mapHostFrame(v: FfiNormalizedHostFrame): RustNormalizedHostFrame = RustNormalizedHostFrame(
        kindName = v.kind.name,
        domainName = v.domain.name,
        wireType = v.wireType,
        subId = v.subId,
        reqId = v.reqId,
        machineNodeId = v.machineNodeId,
        machineName = v.machineName,
        threadId = v.threadId,
        itemId = v.itemId,
        botId = v.botId,
        boardId = v.boardId,
        terminalId = v.terminalId,
        cwd = v.cwd,
        sequence = v.sequence?.toLong(),
        epoch = v.epoch,
        ok = v.ok,
        count = v.count?.toInt(),
        errorCode = v.errorCode,
        errorMessage = v.errorMessage,
        hasReplayGap = v.hasReplayGap,
        requiresResync = v.requiresResync,
        rawJson = v.rawJson,
        tabsComplete = v.tabsComplete,
    )

    fun toFfiDeliveryInput(v: RustInternalDeliveryInput): FfiInternalDeliveryInput = FfiInternalDeliveryInput(
        text = v.text,
        messageId = v.messageId,
        createdBy = v.createdBy,
        senderThreadId = v.senderThreadId,
        creationSource = v.creationSource,
        scheduledTaskId = v.scheduledTaskId,
        hasGuest = v.hasGuest,
        senderBotId = v.senderBotId,
        senderBotName = v.senderBotName,
    )

    fun mapStrippedEnvelope(v: FfiStrippedInternalEnvelope): RustStrippedInternalEnvelope =
        RustStrippedInternalEnvelope(v.summary, v.body, v.senderLabel, v.senderThreadId, v.senderMachine)

    fun mapGateScriptOutput(v: FfiGateScriptOutputFrame): RustGateScriptOutputFrame =
        RustGateScriptOutputFrame(v.nonce, v.output, v.promptWithoutGateFrame)

    fun mapRemoteReports(v: FfiRemoteReportsMessage): RustRemoteReportsMessage = RustRemoteReportsMessage(
        reports = v.reports.map(::mapRemoteReport),
        outside = v.outside,
    )

    private fun mapRemoteReport(v: FfiRemoteReport): RustRemoteReport = RustRemoteReport(
        id = v.id,
        sequence = v.sequence?.toInt(),
        threadId = v.threadId,
        machine = v.machine,
        status = RustRemoteReportStatus.valueOf(v.status.name),
        statusText = v.statusText,
        observedByGoat = v.observedByGoat,
        body = v.body,
        preview = v.preview,
    )

    fun mapPrWatchWake(v: FfiPrWatchWake): RustPrWatchWake = RustPrWatchWake(
        items = v.items.map(::mapPrWatchItem),
    )

    private fun mapPrWatchItem(v: FfiPrWatchItem): RustPrWatchItem = RustPrWatchItem(
        number = v.number.toLong(),
        url = v.url,
        status = RustPrWatchStatus.valueOf(v.status.name),
        events = v.events.map(::mapPrWatchEvent),
        stoppedWatching = v.stoppedWatching,
    )

    private fun mapPrWatchEvent(v: FfiPrWatchEvent): RustPrWatchEvent = RustPrWatchEvent(
        kind = RustPrWatchStatus.valueOf(v.kind.name),
        count = v.count?.toInt(),
        required = v.required,
        commit = v.commit,
        base = v.base,
        text = v.text,
        details = v.details.map { d: FfiPrWatchDetail -> RustPrWatchDetail(d.text, d.url) },
        earlier = v.earlier,
    )

    fun mapBoardWake(v: FfiBoardWakeInfo): RustBoardWakeInfo = RustBoardWakeInfo(v.boardId, v.summary, v.body)

    fun mapDeliveryClassification(v: FfiInternalDeliveryClassification): RustInternalDeliveryClassification =
        RustInternalDeliveryClassification(
            kind = RustInternalDeliveryKind.valueOf(v.kind.name),
            watchdogCode = v.watchdogCode,
            scheduledTaskId = v.scheduledTaskId,
            senderLabel = v.senderLabel,
            senderThreadId = v.senderThreadId,
            senderMachine = v.senderMachine,
            summary = v.summary,
            body = v.body,
            gateScriptOutput = v.gateScriptOutput?.let(::mapGateScriptOutput),
            remoteReports = v.remoteReports?.let(::mapRemoteReports),
            prWatch = v.prWatch?.let(::mapPrWatchWake),
            boardWake = v.boardWake?.let(::mapBoardWake),
            senderBotId = v.senderBotId,
            senderBotName = v.senderBotName,
            senderIsBot = v.senderIsBot,
        )

    fun toFfiCleanViewInput(v: RustBotChatCleanViewInput): FfiBotChatCleanViewInput = FfiBotChatCleanViewInput(
        isBotChat = v.isBotChat,
        itemKind = FfiBotChatItemKind.valueOf(v.itemKind.name),
        text = v.text,
        streaming = v.streaming,
        hasAttachments = v.hasAttachments,
        toolName = v.toolName,
        messageId = v.messageId,
        createdBy = v.createdBy,
        senderThreadId = v.senderThreadId,
        creationSource = v.creationSource,
        scheduledTaskId = v.scheduledTaskId,
        hasGuest = v.hasGuest,
        senderBotId = v.senderBotId,
        senderBotName = v.senderBotName,
    )

    fun mapCleanViewDecision(v: FfiBotChatCleanViewDecision): RustBotChatCleanViewDecision =
        RustBotChatCleanViewDecision(
            hidden = v.hidden,
            reason = v.reason?.let { r: FfiBotChatSuppressionReason -> RustBotChatSuppressionReason.valueOf(r.name) },
            sanitizedText = v.sanitizedText,
            classification = v.classification?.let(::mapDeliveryClassification),
        )
}
