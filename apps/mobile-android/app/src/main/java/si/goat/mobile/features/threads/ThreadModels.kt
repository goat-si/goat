package si.goat.mobile.features.threads

import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.ffi.RustWorkflowRun
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.threads.detail.CrossThreadCall

/**
 * Presentation-only models for the 120Hz thread detail feed, inline cards, composer, and outbox.
 *
 * Models containing standard Kotlin collections intentionally omit Compose `@Immutable`
 * annotations so strong-skipping stability checks remain truthful.
 */
enum class ThreadMessageKind(val wireName: String) {
    USER("user"),
    ASSISTANT("assistant"),
    TOOL("tool"),
    SUBAGENT("subagent"),
    SYSTEM("system"),
    APPROVAL("approval"),
    ASK("ask"),
    DIFF("diff"),
}

enum class ToolCallStatus {
    RUNNING,
    SUCCEEDED,
    FAILED,
}

data class ToolCallPayload(
    val toolName: String,
    val commandOrPath: String,
    val summary: String,
    val outputPreview: String,
    val status: ToolCallStatus,
    val durationLabel: String,
    val exitCode: Int? = null,
    val itemType: String = "",
    val additions: Int? = null,
    val deletions: Int? = null,
    val isSevereError: Boolean = false,
    val isUsageLimit: Boolean = false,
    val errorLog: String? = null,
)

enum class SubagentRunStatus {
    PENDING,
    RUNNING,
    WAITING,
    IDLE,
    COMPLETED,
    FAILED,
    CANCELLED,
    INTERRUPTED,
    ;

    val isActive: Boolean
        get() = this == PENDING || this == RUNNING || this == WAITING

    val isTerminal: Boolean
        get() = this == COMPLETED || this == FAILED || this == CANCELLED || this == INTERRUPTED
}

data class SubagentCallPayload(
    val subagentId: String,
    val title: String,
    val status: SubagentRunStatus,
    val providerId: String? = null,
    val modelLabel: String? = null,
    val detail: String? = null,
    val durationLabel: String = "",
    val startedAtEpochMs: Long? = null,
    val completedAtEpochMs: Long? = null,
    val childThreadId: String? = null,
    val isProviderNative: Boolean = false,
    val remoteHost: String? = null,
    val workflow: String? = null,
    /** Set when this agent is a workflow run. */
    val workflowRun: RustWorkflowRun? = null,
)

data class DiffPayload(
    val filePath: String,
    val additions: Int,
    val deletions: Int,
    val hunkLines: List<String>,
    val patch: String? = null,
    val patchOmitted: Boolean = false,
    val changedPaths: List<String> = emptyList(),
    val status: ToolCallStatus = ToolCallStatus.SUCCEEDED,
    val hasLineCounts: Boolean = true,
)

enum class InlineDecisionState {
    PENDING,
    APPROVED,
    DENIED,
}

data class InlineApprovalPayload(
    val approvalId: String,
    val title: String,
    val command: String,
    val riskLabel: String,
    val decisionState: InlineDecisionState = InlineDecisionState.PENDING,
    val request: PendingApproval? = null,
    val requestKind: String = "permission",
    val reason: String? = null,
    val allowsSessionApproval: Boolean = true,
    /** The item of the turn that asks. */
    val itemId: String? = null,
    /** Only the item is here. [approvalId] is then an id of the engine, which the computer takes no answer for. */
    val isItemOnly: Boolean = false,
) {
    val isOpen: Boolean get() = decisionState == InlineDecisionState.PENDING && !isItemOnly
}

data class WorkStallNoticePayload(
    val threadId: String,
    val runId: String? = null,
    val lastActivityAt: String? = null,
)

data class InlineAskPayload(
    val askId: String,
    val question: String,
    val options: List<String>,
    val selectedAnswer: String? = null,
    /** The question was closed without an answer. [selectedAnswer] then holds no words of the person. */
    val isWithdrawn: Boolean = false,
    val questionId: String = askId,
    val allowCustomAnswer: Boolean = true,
    val dismissible: Boolean = false,
    val questions: List<UserInputQuestion> = emptyList(),
    val capability: RequestResponseCapability = RequestResponseCapability.LIVE,
    val header: String? = null,
    val optionDescriptions: Map<String, String> = emptyMap(),
    val optionIdToLabel: Map<String, String> = emptyMap(),
    /** A decision takes the id of one option or words, and never answers by question. */
    val isDecision: Boolean = false,
    /** The item of the turn that asks. */
    val itemId: String? = null,
    /** Only the item is here yet. [askId] is then an id of the engine, which the computer takes no answer for. */
    val isItemOnly: Boolean = false,
    /** What [askId] was while only the item was here. */
    val itemOnlyId: String? = null,
    /** The computer sent no question, only a summary. */
    val isSummaryOnly: Boolean = false,
    val multiSelect: Boolean = false,
)

enum class AttachmentKind(val label: String) {
    FILE("File"),
    IMAGE("Image"),
    CODE_SNIPPET("Snippet"),
    DIFF("Diff"),
}

data class ComposerAttachment(
    val id: String,
    val name: String,
    val kind: AttachmentKind,
    val sizeLabel: String,
    val uriString: String? = null,
    val mimeType: String? = null,
    val sizeBytes: Long? = null,
)

data class ComposerModelOption(
    val id: String,
    val label: String,
    val provider: String,
    val efforts: List<String>,
    val modes: List<String>,
    val providerInstanceId: String? = null,
    val isDefault: Boolean = false,
    val isLegacy: Boolean = false,
    val isHidden: Boolean = false,
    val canHide: Boolean = true,
    val isUnavailable: Boolean = false,
    val subtitle: String? = null,
    val subProvider: String? = null,
    val providerSources: List<ComposerProviderModelSource> = emptyList(),
    val defaultEffort: String? = null,
    val details: ComposerModelDetails = ComposerModelDetails(),
    val capabilities: ComposerModelCapabilities = ComposerModelCapabilities(),
    /** What runs this account ("codex"), whatever the account is called. It decides the provider mark. */
    val providerDriver: String? = null,
    /** `#rrggbb` of the account's dot, null for none ([providerAccountLooks]). */
    val providerAccentColor: String? = null,
    /** The plan or workspace the computer reports for the account, with addresses masked. */
    val providerAccountLabel: String? = null,
    val providerMaskedEmail: String? = null,
    /** True when another enabled account has the same driver, so the account has to be named. */
    val providerHasSiblings: Boolean = false,
) {
    /** Stable composite key distinguishing shared slugs like `"default"` across providers. */
    val selectionKey: String get() = "${providerInstanceId.orEmpty()}::$id"

    /** One account. [provider] is only its name, which two accounts can share. */
    val providerInstanceKey: String get() = providerInstanceId?.trim()?.ifEmpty { null } ?: provider

    companion object {
        /**
         * Resolves a model option by `(providerInstanceId, modelId)` first so shared slugs like
         * `"default"` never collide across providers (e.g., Pi stealing Codex/Antigravity's logo).
         */
        fun resolve(
            models: List<ComposerModelOption>,
            modelId: String,
            providerInstanceId: String? = null,
            fallbackProviderId: String? = null,
        ): ComposerModelOption? {
            val normalizedId = modelId.trim()
            if (normalizedId.isEmpty() || models.isEmpty()) return null
            val hint = providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
                ?: fallbackProviderId?.trim()?.takeIf { it.isNotEmpty() }
            if (hint != null) {
                models.firstOrNull { it.id == normalizedId && it.providerInstanceId == hint }?.let { return it }
                val lowerHint = hint.lowercase()
                models.firstOrNull { opt ->
                    val optInst = opt.providerInstanceId?.lowercase()
                    opt.id == normalizedId && (
                        optInst == lowerHint ||
                            opt.provider.lowercase() == lowerHint ||
                            (optInst != null && (optInst.startsWith("$lowerHint:") || optInst.startsWith("$lowerHint-")))
                        )
                }?.let { return it }
                val slugMatches = models.filter { it.id == normalizedId }
                // Never fall back to an unrelated provider when a specific provider was identified
                // and the slug is generic `"default"`, shared across multiple providers, or owned
                // by a different explicit provider instance.
                if (normalizedId.equals("default", ignoreCase = true) ||
                    slugMatches.size > 1 ||
                    slugMatches.any { !it.providerInstanceId.isNullOrBlank() }
                ) {
                    return null
                }
                return slugMatches.singleOrNull()
            }
            return models.filter { it.id == normalizedId }.singleOrNull()
        }
    }
}

data class ComposerSelection(
    val modelId: String = "",
    val modelLabel: String = "Choose model",
    val effort: String = "",
    val mode: String = "",
    val providerInstanceId: String? = null,
    val runtimeMode: String = ComposerRuntimeMode.DEFAULT.englishLabel,
    val optionSelections: Map<String, ComposerOptionValue> = emptyMap(),
)

enum class SuggestionTrigger(val prefix: Char) {
    MENTION('@'),
    SLASH('/'),
    SKILL('$'),
    PULL_REQUEST('#'),
}

data class ComposerSuggestion(
    val id: String,
    val trigger: SuggestionTrigger,
    val insertText: String,
    val title: String,
    val subtitle: String,
    /** Other names it is found by. */
    val aliases: List<String> = emptyList(),
)

enum class OutboxStatus {
    QUEUED,
    SENDING,
    FAILED,
}

data class OutboxMessageItem(
    val id: String,
    val threadId: String,
    val text: String,
    val selection: ComposerSelection = ComposerSelection(),
    val attachments: List<ComposerAttachment> = emptyList(),
    val status: OutboxStatus,
    val errorReason: String? = null,
    val createdRelativeLabel: String = "now",
    val intent: ThreadFeedInputIntent = ThreadFeedInputIntent.NORMAL,
    val isCreation: Boolean = false,
    /** Queued by a child, a board or a routine. It shows as [delivery]'s card and never as something the person wrote. */
    val isInternalDelivery: Boolean = false,
    val delivery: ThreadFeedItem? = null,
    /** The id this phone sent the message with; the computer logs it with the message it accepted. */
    val clientRequestId: String? = null,
    /** The other bot a bot-chat message was written to; it is not a message to the chat it waits in. */
    val routedBotId: String? = null,
    val routedBotName: String? = null,
    /** Waits for a turn of its own model, so it cannot join the turn that runs now. */
    val hasModelOverride: Boolean = false,
    /** What the message quotes. [text] is only what the person wrote. */
    val quote: QuotedMessage? = null,
    /** What the computer calls the message, or the request that sent it while it has no name there yet. */
    val hostMessageId: String? = null,
) {
    /** Whether this message could join a running turn. The turn has to take it too. */
    val canSteerNow: Boolean get() = !intent.isSteer && !hasModelOverride
}

data class ThreadRunBoundary(
    val runId: String,
    val startedAtEpochMs: Long? = null,
    val finishedAtEpochMs: Long? = null,
    /** The log has not said when it ended. The phone only heard that nothing runs any more, or that another turn began. */
    val isEndGuessed: Boolean = false,
)

/**
 * What a `user.notified` line reports on, as newer computers write it beside the text (`UserNotified.work`). An older
 * computer sends only the text.
 */
data class ThreadNotifiedWork(
    /** `child` for a worker of the bot, `schedule` for a scheduled task. */
    val kind: String,
    val title: String,
    val state: String,
    val threadId: String? = null,
    val runId: String? = null,
    val taskId: String? = null,
)

/** A finished tool call whose result names an artifact, as the computer logged it. It may have only read the artifact. */
data class ArtifactToolCall(val toolName: String, val inputJson: String, val outputJson: String)

data class ThreadFeedItem(
    val id: String,
    val kind: ThreadMessageKind,
    val authorLabel: String,
    val body: String,
    val timestampLabel: String,
    val isStreaming: Boolean = false,
    val toolCall: ToolCallPayload? = null,
    val subagent: SubagentCallPayload? = null,
    val diff: DiffPayload? = null,
    val approval: InlineApprovalPayload? = null,
    val ask: InlineAskPayload? = null,
    val attachments: List<ComposerAttachment> = emptyList(),
    val runId: String? = null,
    val createdAtEpochMs: Long? = null,
    val isReasoning: Boolean = false,
    val artifacts: List<TurnArtifactTarget> = emptyList(),
    val artifactCall: ArtifactToolCall? = null,
    val hasInlineApp: Boolean = false,
    val revision: String? = null,
    val phase: ThreadFeedAnswerPhase? = null,
    val seq: Long? = null,
    val stallNotice: WorkStallNoticePayload? = null,
    val isNotificationAck: Boolean = false,
    val readAtEpochMs: Long? = null,
    val isInternalDelivery: Boolean = false,
    val deliverySenderLabel: String? = null,
    val deliverySenderThreadId: String? = null,
    /** The sender the computer itself logged. [deliverySenderThreadId] can come from the message's words, which prove nothing. */
    val recordedSenderThreadId: String? = null,
    val crossThreadCall: CrossThreadCall? = null,
    /** How a user message reached the agent; a steer splits its turn's work and shows the Steer badge. */
    val intent: ThreadFeedInputIntent = ThreadFeedInputIntent.NORMAL,
    /** The agent was stopped in the middle of this item. */
    val wasInterrupted: Boolean = false,
    /** Who wrote a `user.notified` line: `session`, `fallback`, `fixed`, `watchdog` or `proactive`. Null for every other item. */
    val source: String? = null,
    /** The finished work this notification is about, when the computer names it. */
    val work: ThreadNotifiedWork? = null,
    /** What the computer calls this message in its log. [id] can be spelled in other ways. Null when the log names none. */
    val hostMessageId: String? = null,
    /** What a message of the person quotes. [body] is only what the person wrote. */
    val quote: QuotedMessage? = null,
) {
    /** Stable composite key for 120Hz LazyColumn reuse without ID collisions across item kinds. */
    val compositeKey: String get() = "${kind.wireName}:$id"
}

data class ThreadDetailSnapshot(
    val threadId: String,
    val title: String,
    val environmentName: String,
    val modelLabel: String,
    val isStreaming: Boolean,
    val items: List<ThreadFeedItem>,
    val unreadBelowCount: Int = 0,
    val composerSelection: ComposerSelection = ComposerSelection(),
    val availableModels: List<ComposerModelOption> = emptyList(),
    val outbox: List<OutboxMessageItem> = emptyList(),
    val suggestions: List<ComposerSuggestion> = emptyList(),
    val isOffline: Boolean = false,
    val feed: ThreadFeedSource? = null,
    val pendingApprovals: List<PendingApproval> = emptyList(),
    val pendingUserInputs: List<PendingUserInput> = emptyList(),
    val pendingResends: List<si.goat.mobile.features.threads.detail.ThreadPendingResendRequest> = emptyList(),
    val canOperateThread: Boolean = true,
    val hasMoreHistory: Boolean = false,
    /** The first line of the log that is loaded. A page without a message moves only this. Null when it is not known. */
    val oldestSeq: Long? = null,
    /**
     * RN ThreadRouteScreen `localWorkspaceAvailable`: a remote thread, or a cloud thread whose state shows the local
     * workspace. Git controls need it (ThreadHeader.tsx:171-177). The live client fills it; demo threads are local.
     */
    val localWorkspaceAvailable: Boolean = true,
    val projectName: String = "",
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    /** False on synthetic placeholder snapshots until cache or `read_page` hydrates history. */
    val hasLoadedHistory: Boolean = true,
    /** Non-null when `read_page` failed while uncached (distinct from offline). */
    val loadError: String? = null,
    /** What the thread showed when its computer began the log anew. It stays until the new log says something. */
    val outdated: ThreadOutdatedRows? = null,
    /** Where lines between two rows are still on their way. */
    val gaps: List<si.goat.mobile.core.rpc.ThreadHistoryGap> = emptyList(),
)

/** The rows and turns of a log that is gone. */
data class ThreadOutdatedRows(val itemIds: Set<String>, val runIds: Set<String>)
