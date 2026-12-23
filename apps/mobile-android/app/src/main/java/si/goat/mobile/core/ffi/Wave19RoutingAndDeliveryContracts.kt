package si.goat.mobile.core.ffi

import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Pure-Kotlin Wave 19-R contracts for R-19A (RPC remote command gates & routed envelopes),
 * R-19B (remote catalog metadata lookup, `read_page` hydration, peer subscription planner),
 * and R-19C (exhaustive `HostFrame` router, internal delivery, Bot Chat D3 clean view).
 */

// ---- R-19A: Remote Command Gates & Routed RPC Envelopes ----

data class RustRemoteCommandGateFlags(
    val remotePanels: Boolean = false,
    val remoteSettings: Boolean = false,
    val remoteStorageSupported: Boolean? = null,
    val remoteProviderSetup: Boolean = false,
    val remoteProviderFlowsSupported: Boolean? = null,
    val remoteMcpEdit: Boolean = false,
    val remoteSourceControl: Boolean = false,
    val remoteComputerUse: Boolean = false,
    val remoteDevices: Boolean = false,
    val remoteSecrets: Boolean = false,
    val remoteMemory: Boolean = false,
    val remoteFleetRouting: Boolean = false,
    val remoteBots: Boolean = false,
    val remoteSkillsMcp: Boolean = false,
    /** The host passes rewinds, version switches and restore previews on to another computer (PR #7061). */
    val remoteConversationBranching: Boolean = false,
    /** The host answers patch_provider_accounts (PR #7103). Null before its status, false from an older host. */
    val multiAccountSettingsSupported: Boolean? = null,
)

data class RustRemoteCommandBlock(
    val category: String,
    val code: String,
    val reason: String,
    val detailMessage: String,
    val retryable: Boolean,
)

/** Redacted `toString()` prevents raw RPC payload contents from leaking into logs. */
internal class RustRoutedRpcEnvelope(
    val method: String,
    val targetNodeId: String,
    val transportEnvId: String,
    val isRemote: Boolean,
    val injectedMachine: MobileWireFfi.WireMachineRef?,
    val wireHeaderKind: String,
    val payloadJson: String,
) {
    override fun toString(): String =
        "RustRoutedRpcEnvelope(method=$method, targetNodeId=$targetNodeId, transportEnvId=$transportEnvId, isRemote=$isRemote, wireHeaderKind=$wireHeaderKind, payloadJson=[REDACTED])"
}

internal sealed interface RustRoutedRpcResult {
    data class Ok(val envelope: RustRoutedRpcEnvelope) : RustRoutedRpcResult
    data class Rejected(val code: String, val reason: String) : RustRoutedRpcResult
    data object Unavailable : RustRoutedRpcResult
}

internal sealed interface RustRemoteGateCheckResult {
    data object Allowed : RustRemoteGateCheckResult
    data class Blocked(val block: RustRemoteCommandBlock) : RustRemoteGateCheckResult
    data class Rejected(val reason: String) : RustRemoteGateCheckResult
    data object Unavailable : RustRemoteGateCheckResult
}

// ---- R-19B: Remote Catalog, read_page Hydration & Peer Subscription Planner ----

data class RustCardModelOption(val id: String, val value: String, val isBool: Boolean)

data class RustResolvedCardMetadata(
    val nodeId: String,
    val rawThreadId: String,
    val title: String?,
    val machineDisplayName: String?,
    val projectId: String?,
    val parentThreadId: String?,
    val workspaceCwd: String?,
    val workspaceRoot: String?,
    val worktreePath: String?,
    val branch: String?,
    val providerInstanceId: String?,
    val modelId: String?,
    val modelOptions: List<RustCardModelOption>,
    val interactionMode: String?,
    val runtimeMode: String?,
    val isRelayed: Boolean,
    val isSynthetic: Boolean,
    val transportEnvironmentId: String,
    val appliedSeq: Long?,
    val cardSeq: Long,
    val updatedAtMs: Long,
)

data class RustHydratedThreadMetadata(
    val machineNodeId: String?,
    val machineDisplayName: String?,
    val rawThreadId: String,
    val title: String?,
    val projectId: String?,
    val parentThreadId: String?,
    val workspaceCwd: String?,
    val workspaceRoot: String?,
    val worktreePath: String?,
    val branch: String?,
    val providerInstanceId: String?,
    val modelId: String?,
    val modelOptions: List<RustCardModelOption>,
    val interactionMode: String?,
    val runtimeMode: String?,
    val titleSeq: Long?,
    val engineSeq: Long?,
    val modeSeq: Long?,
    val workspaceSeq: Long?,
    val highestLineSeq: Long?,
    val hydratedFromReadPage: Boolean,
    val hasAuthoritativeCard: Boolean,
)

enum class RustRemoteSubscriptionTopic { PROVIDERS, SETTINGS, ARTIFACTS, MEMORY, PROJECTS }

enum class RustRemotePeerReachability { UNKNOWN, REACHABLE, UNREACHABLE, OFFLINE }

enum class RustRemoteSubscriptionTransportMode { HUB_RELAYED, PAIRED_PHONE_ONE_HOP }

enum class RustRemoteSubscriptionSkipReason {
    SELF_MACHINE,
    DISABLED,
    NOT_REACHABLE,
    CAPABILITY_UNSUPPORTED,
    PHONE_ONE_HOP_REQUIRED,
    INVALID_NODE_ID,
    CONFLATED_PEN_NODE_ID,
    INVALID_DISPLAY_NAME,
}

data class RustRemoteSubscriptionCapabilities(
    val remoteSettings: Boolean = false,
    val remoteArtifacts: Boolean = false,
    val remoteMemory: Boolean = false,
    val remoteProjects: Boolean = false,
)

data class RustRemoteFleetPeerInput(
    val nodeId: String,
    val displayName: String,
    val enabled: Boolean,
    val reachability: RustRemotePeerReachability,
    val isHub: Boolean = false,
)

data class RustActiveRemoteSubscription(
    val nodeId: String,
    val topic: RustRemoteSubscriptionTopic,
    val subId: String,
)

data class RustPlannedRemoteSubscriptionFrame(
    val nodeId: String,
    val displayName: String,
    val topic: RustRemoteSubscriptionTopic,
    val frameType: String,
    val subId: String,
    val wireJson: String,
)

data class RustPlannedRemoteUnsubscribeFrame(
    val nodeId: String,
    val topic: RustRemoteSubscriptionTopic,
    val subId: String,
    val wireJson: String,
)

data class RustSkippedRemoteSubscription(
    val nodeId: String,
    val topic: RustRemoteSubscriptionTopic?,
    val reason: RustRemoteSubscriptionSkipReason,
)

data class RustRemoteSubscriptionPlan(
    val subscribe: List<RustPlannedRemoteSubscriptionFrame>,
    val unsubscribe: List<RustPlannedRemoteUnsubscribeFrame>,
    val skipped: List<RustSkippedRemoteSubscription>,
)

// ---- R-19C: HostFrame Router, Internal Delivery & Bot Chat D3 Clean View ----

data class RustNormalizedHostFrame(
    val kindName: String,
    val domainName: String,
    val wireType: String,
    val subId: String?,
    val reqId: String?,
    val machineNodeId: String?,
    val machineName: String?,
    val threadId: String?,
    val itemId: String?,
    val botId: String?,
    val boardId: String?,
    val terminalId: String?,
    val cwd: String?,
    val sequence: Long?,
    val epoch: String?,
    val ok: Boolean?,
    val count: Int?,
    val errorCode: String?,
    val errorMessage: String?,
    val hasReplayGap: Boolean,
    val requiresResync: Boolean,
    val rawJson: String,
    /** Whether the host named every open browser tab in the list that just ended. Null when it does not say. */
    val tabsComplete: Boolean? = null,
)

enum class RustInternalDeliveryKind {
    AUTOMATION,
    REMOTE_REPORTS,
    PR_WATCH,
    BOARD_WAKE,
    WATCHDOG,
    RUNTIME_NOTE,
    DECISION,
    CROSS_THREAD,
    SYSTEM_NOTICE,
}

data class RustInternalDeliveryInput(
    val text: String,
    val messageId: String? = null,
    val createdBy: String? = null,
    val senderThreadId: String? = null,
    val creationSource: String? = null,
    val scheduledTaskId: String? = null,
    val hasGuest: Boolean = false,
    /** The bot whose own chat [senderThreadId] is, as this phone's roster names it. Null when it is no bot's chat. */
    val senderBotId: String? = null,
    val senderBotName: String? = null,
)

data class RustStrippedInternalEnvelope(
    val summary: String,
    val body: String,
    val senderLabel: String?,
    val senderThreadId: String?,
    val senderMachine: String?,
)

data class RustGateScriptOutputFrame(
    val nonce: String,
    val output: String,
    val promptWithoutGateFrame: String,
)

enum class RustRemoteReportStatus { COMPLETED, PROGRESS, NEEDS_INPUT, FAILED, UNKNOWN }

data class RustRemoteReport(
    val id: String,
    val sequence: Int?,
    val threadId: String?,
    val machine: String?,
    val status: RustRemoteReportStatus,
    val statusText: String,
    val observedByGoat: Boolean,
    val body: String,
    val preview: String,
)

data class RustRemoteReportsMessage(
    val reports: List<RustRemoteReport>,
    val outside: String,
)

enum class RustPrWatchStatus {
    MERGED, CLOSED, STOPPED, CHECKS_FAILED, CONFLICT, QUEUE_REMOVED,
    REBASE, APPROVAL, COMMENT, CHECKS_PASSED, NO_CHECKS, OTHER,
}

data class RustPrWatchDetail(val text: String, val url: String?)

data class RustPrWatchEvent(
    val kind: RustPrWatchStatus,
    val count: Int?,
    val required: Boolean,
    val commit: String?,
    val base: String?,
    val text: String?,
    val details: List<RustPrWatchDetail>,
    val earlier: Boolean,
)

data class RustPrWatchItem(
    val number: Long,
    val url: String,
    val status: RustPrWatchStatus,
    val events: List<RustPrWatchEvent>,
    val stoppedWatching: Boolean,
)

data class RustPrWatchWake(val items: List<RustPrWatchItem>)

data class RustBoardWakeInfo(val boardId: String?, val summary: String, val body: String)

data class RustInternalDeliveryClassification(
    val kind: RustInternalDeliveryKind,
    val watchdogCode: String?,
    val scheduledTaskId: String?,
    val senderLabel: String?,
    val senderThreadId: String?,
    val senderMachine: String?,
    val summary: String,
    val body: String,
    val gateScriptOutput: RustGateScriptOutputFrame?,
    val remoteReports: RustRemoteReportsMessage?,
    val prWatch: RustPrWatchWake?,
    val boardWake: RustBoardWakeInfo?,
    val senderBotId: String? = null,
    val senderBotName: String? = null,
    val senderIsBot: Boolean = false,
)

enum class RustBotChatItemKind { USER_MESSAGE, ASSISTANT_MESSAGE, TURN_MEMORY, TOOL_CALL, SYSTEM_ROW }

enum class RustBotChatSuppressionReason {
    INTERNAL_DELIVERY,
    SILENT_OR_NO_REPLY,
    EMPTY_AFTER_PROTOCOL_SANITIZE,
    BOT_CHAT_RECALLED_MEMORY_HIDDEN,
    BOT_CHAT_WORK_TRACE_HIDDEN,
}

data class RustBotChatCleanViewInput(
    val isBotChat: Boolean,
    val itemKind: RustBotChatItemKind,
    val text: String,
    val streaming: Boolean = false,
    val hasAttachments: Boolean = false,
    val toolName: String? = null,
    val messageId: String? = null,
    val createdBy: String? = null,
    val senderThreadId: String? = null,
    val creationSource: String? = null,
    val scheduledTaskId: String? = null,
    val hasGuest: Boolean = false,
    val senderBotId: String? = null,
    val senderBotName: String? = null,
)

data class RustBotChatCleanViewDecision(
    val hidden: Boolean,
    val reason: RustBotChatSuppressionReason?,
    val sanitizedText: String?,
    val classification: RustInternalDeliveryClassification?,
)
