package si.goat.mobile.core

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
    SYSTEM("system"),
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
)

data class DiffPayload(
    val filePath: String,
    val additions: Int,
    val deletions: Int,
    val hunkLines: List<String>,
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
)

data class ComposerSelection(
    val modelId: String = "claude-sonnet-4",
    val modelLabel: String = "Claude Sonnet 4",
    val effort: String = "High",
    val mode: String = "Code",
)

enum class SuggestionTrigger(val prefix: Char) {
    MENTION('@'),
    SLASH('/'),
}

data class ComposerSuggestion(
    val id: String,
    val trigger: SuggestionTrigger,
    val insertText: String,
    val title: String,
    val subtitle: String,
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
)

data class ThreadFeedItem(
    val id: String,
    val kind: ThreadMessageKind,
    val authorLabel: String,
    val body: String,
    val timestampLabel: String,
    val isStreaming: Boolean = false,
    val toolCall: ToolCallPayload? = null,
    val diff: DiffPayload? = null,
    val attachments: List<ComposerAttachment> = emptyList(),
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
    val canOperateThread: Boolean = true,
    val hasMoreHistory: Boolean = false,
)
