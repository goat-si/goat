package si.goat.mobile.core.ffi

/**
 * Pure-Kotlin Wave 20-R contracts for `composer_subagent_ffi` (24 exports):
 * R-20C (subagent/subthread classifier, nested fold, turn thread cards) and
 * R-20D (composer triggers, slash menu & routing, `<goat_context>` records).
 */

// ---- R-20C: child classification, nested fold & turn thread cards ----

enum class RustThreadChildKind { ROOT, SIDE_CHAT, SUBAGENT, LAUNCHED_SUBTHREAD }

enum class RustSubagentOrigin { LOCAL_PARENT, LINEAGE_SUBAGENT, REMOTE_DELEGATED, PROVIDER_NATIVE }

enum class RustOrganizedParentMode { UNSPECIFIED, DETACHED, PARENT }

data class RustThreadChildClassificationInput(
    val threadId: String,
    val parentThreadId: String? = null,
    val lineageRelationship: String? = null,
    val sideChatOf: String? = null,
    val launchedByKind: String? = null,
    val launchedByVia: String? = null,
    val launchedByThreadId: String? = null,
    val launchedByEnvironmentId: String? = null,
    val isProviderNative: Boolean,
    val isPinned: Boolean,
    val organizedParentMode: RustOrganizedParentMode,
    val organizedParentThreadId: String? = null,
)

data class RustThreadChildClassification(
    val kind: RustThreadChildKind,
    val subagentOrigin: RustSubagentOrigin?,
    val isRemoteDelegated: Boolean,
    val foldsUnderLauncherRow: Boolean,
    val hiddenFromTopLevelList: Boolean,
    val targetParentThreadId: String?,
    val targetParentEnvironmentId: String?,
)

enum class RustLaunchChildState { ATTENTION, WORKING, FINISHED }

enum class RustLaunchLift { APPROVAL, INPUT, WORKING, UNSEEN }

data class RustThreadFoldNodeInput(
    val scopedId: String,
    val rawThreadId: String,
    val machineId: String,
    val classification: RustThreadChildClassificationInput,
    val isArchived: Boolean,
    val isSnoozed: Boolean,
    val isSettled: Boolean,
    val hasPendingApproval: Boolean,
    val hasPendingInput: Boolean,
    val hasChildAttention: Boolean,
    val isRunning: Boolean,
    val isUnreadOrWoke: Boolean,
    val updatedAtMs: Long,
    val hostChildRunning: Int,
    val hostChildNeedsYou: Int,
)

data class RustThreadFoldOptions(
    val includeActiveLocalSubagents: Boolean,
    val maxIndentDepth: Int,
)

data class RustFoldedNestedChild(
    val scopedId: String,
    val parentScopedId: String,
    val rootScopedId: String,
    val kind: RustThreadChildKind,
    val subagentOrigin: RustSubagentOrigin?,
    val depth: Int,
    val visualIndentDepth: Int,
    val state: RustLaunchChildState,
    val lift: RustLaunchLift?,
)

data class RustMixedFoldSummary(
    val parentScopedId: String,
    val subthreadCount: Int,
    val subagentCount: Int,
    val totalCount: Int,
    val running: Int,
    val needsYou: Int,
    val unseen: Int,
    val dots: List<RustLaunchChildState>,
    val summaryText: String,
)

data class RustHostChildCounts(
    val total: Int,
    val running: Int,
    val needsYou: Int,
)

data class RustThreadFoldResult(
    val rootScopedIds: List<String>,
    val nestedChildren: List<RustFoldedNestedChild>,
    val summaries: List<RustMixedFoldSummary>,
    val stateById: Map<String, RustLaunchChildState>,
    val liftByParentId: Map<String, RustLaunchLift>,
    val foldedUnseenIds: List<String>,
    val hiddenSubagentIds: List<String>,
    val excludedIds: List<String>,
)

enum class RustGoatThreadCallKind { LAUNCH, CREATE_MANY, SSH_LAUNCH, TASK, SEND }

enum class RustTurnThreadCardVia { LAUNCH, SEND }

data class RustTurnThreadItemInput(
    val runId: String? = null,
    val itemId: String,
    val itemType: String,
    val status: String? = null,
    val toolName: String? = null,
    val inputJson: String? = null,
    val outputJson: String? = null,
    val outputOmitted: Boolean,
    val targetThreadId: String? = null,
    val title: String? = null,
    val targetModel: String? = null,
    val targetProviderInstanceId: String? = null,
    val targetMachineName: String? = null,
    val targetMachineNodeId: String? = null,
    val launchedVia: String? = null,
)

data class RustTurnThreadTarget(
    val runId: String,
    val threadId: String,
    val title: String?,
    val via: RustTurnThreadCardVia,
    val callKind: RustGoatThreadCallKind?,
    val isSubagent: Boolean,
    val host: String?,
    val nodeId: String?,
    val placed: Boolean,
    val sourceItemId: String?,
    /** The bot whose own chat a message reached. */
    val targetBotId: String? = null,
    val targetBotName: String? = null,
    val targetIsBot: Boolean = false,
    /** The latest message the run sent there, on one line. */
    val messagePreview: String? = null,
    val modelLabel: String? = null,
    val providerLabel: String? = null,
)

data class RustKnownMachineEntry(
    val nodeId: String,
    val name: String,
)

data class RustTurnThreadCardLookup(
    val threadId: String,
    val machineNodeId: String?,
    val machineName: String?,
    val ambiguous: Boolean,
    val unknownHost: String?,
)

data class RustKeptThreadPlace(
    val host: String?,
    val nodeId: String?,
)

// ---- R-20D: composer triggers, slash menu & context records ----

enum class RustCanonicalTriggerKind { MENTION, SKILL, SLASH_COMMAND, PULL_REQUEST }

enum class RustCanonicalMentionPrefix { BOT, CAPABILITY, SKILL, APP, WINDOW, FILE, THREAD, TAB }

enum class RustComposerSurface { THREAD, SIDE_CHAT, NEW_TASK, BOT_CHAT }

data class RustParsedMentionQuery(
    val prefix: RustCanonicalMentionPrefix?,
    val query: String,
    val rawQuery: String,
)

data class RustCanonicalTriggerMatch(
    val kind: RustCanonicalTriggerKind,
    val query: String,
    val rawQuery: String,
    val mentionPrefix: RustCanonicalMentionPrefix?,
    val atMessageStart: Boolean,
    val rangeStartUtf8: Int,
    val rangeEndUtf8: Int,
    val rangeStartUtf16: Int,
    val rangeEndUtf16: Int,
)

data class RustCanonicalTokenReplacement(
    val text: String,
    val cursorUtf16: Int,
)

data class RustMentionCategoryItem(
    val id: String,
    val prefix: RustCanonicalMentionPrefix,
    val insertPrefix: String,
    val label: String,
    val description: String,
)

data class RustProviderSlashCommandInput(
    val name: String,
    val description: String,
)

data class RustSlashSkillInput(
    val name: String,
    val displayName: String? = null,
    val description: String,
    val aliases: List<String> = emptyList(),
)

data class RustComposerSlashContext(
    val surface: RustComposerSurface,
    val hasThread: Boolean,
    val atMessageStart: Boolean,
    val canOpenModel: Boolean,
    val canOpenStatus: Boolean,
    val offersBoard: Boolean,
    val allowInteractionMode: Boolean,
    val providerOffersPlan: Boolean,
    val offersSideChat: Boolean,
    val offersFork: Boolean,
    val reservesFork: Boolean,
    val offersClear: Boolean,
    val offersUsageLimits: Boolean,
    val hasCompactableConversation: Boolean,
    val providerDriver: String? = null,
    val providerCommands: List<RustProviderSlashCommandInput> = emptyList(),
    val skills: List<RustSlashSkillInput> = emptyList(),
)

enum class RustComposerSlashActionKind {
    OPEN_MODEL_PICKER,
    OPEN_STATUS,
    OPEN_BOARD,
    SET_PLAN_MODE,
    SET_DEFAULT_MODE,
    FORK,
    CLEAR,
    OPEN_USAGE_LIMITS,
    INSERT_TEXT,
    INSERT_SKILL,
}

data class RustComposerSlashMenuItem(
    val id: String,
    val section: String,
    val name: String,
    val label: String,
    val description: String,
    val action: RustComposerSlashActionKind,
    val insertText: String?,
    val isProviderCommand: Boolean,
)

sealed interface RustComposerSlashRoute {
    data class PassThrough(val text: String) : RustComposerSlashRoute
    data class OpenSideChat(val prompt: String) : RustComposerSlashRoute
    data class OpenModelPicker(val query: String) : RustComposerSlashRoute
    data object OpenStatus : RustComposerSlashRoute
    data object OpenBoard : RustComposerSlashRoute
    data object SetPlanMode : RustComposerSlashRoute
    data object SetDefaultMode : RustComposerSlashRoute
    data object ForkThread : RustComposerSlashRoute
    data object ClearSession : RustComposerSlashRoute
    data object OpenUsageLimits : RustComposerSlashRoute
    data class ProviderCommand(val name: String, val args: String, val rawText: String) : RustComposerSlashRoute
}

enum class RustComposerCapabilityKind { BROWSER, COMPUTER_USE, PHONE }

enum class RustComposerSendPath { SEND_INPUT, START_THREAD, CREATE_SIDE_CHAT, GOAT_BOT_SEND, REWIND_BRANCH }

enum class RustComposerContextRecordKind { TAB, APP, WINDOW, THREAD, BOT }

data class RustComposerContextRecordInput(
    val kind: RustComposerContextRecordKind,
    val mentionId: String,
    val primaryId: String,
    val secondaryId: String? = null,
    val label: String? = null,
    val secondaryLabel: String? = null,
    val url: String? = null,
    val browserInstanceId: String? = null,
    val machineNodeId: String? = null,
    val machineName: String? = null,
    val alwaysAttach: Boolean,
    /** The bot whose own chat this thread is, when it was picked as a bot. */
    val botId: String? = null,
    val botName: String? = null,
)

data class RustComposerSendSerializeOptions(
    val structuredRecords: Boolean,
    /** Leaves goat-thread:// links as written, for a new task or a bot. */
    val keepThreadLinks: Boolean = false,
    /** The machine the message goes to. Its own threads name no machine. */
    val targetEnvironmentId: String? = null,
)

sealed interface RustComposerContextError {
    data class TooManyRecords(val count: Int, val max: Int) : RustComposerContextError
    data object MultipleBotTargets : RustComposerContextError
    data class InvalidField(val field: String, val reason: String) : RustComposerContextError
    data object InternalError : RustComposerContextError
}

data class RustPreparedComposerMessage(
    val text: String,
    val contextRecordsJson: String,
    val contextRecordCount: Int,
    val capabilities: List<RustComposerCapabilityKind>,
    val hasRemoteThreadContext: Boolean,
    val remoteThreadMachineNames: List<String>,
    val botTargetId: String?,
    val strippedRecordCount: Int,
)

data class RustExtractedGoatContext(
    val text: String,
    val capabilities: List<RustComposerCapabilityKind>,
)

// ---- Shim contract ----

/**
 * Implemented by `DirectWave20ComposerSubagentUniFfi` in both `uniffiDirect` and `uniffiStub`.
 * A null return means the native library is unavailable. Functions whose Rust answer is itself optional
 * return [RustFfiOutcome], so "no match" (`Ok(null)`) stays distinct from `Unavailable`.
 */
interface Wave20ComposerSubagentFfi {
    fun classifyThreadChild(input: RustThreadChildClassificationInput): RustThreadChildClassification?
    fun foldNestedThreadTree(nodes: List<RustThreadFoldNodeInput>, options: RustThreadFoldOptions): RustThreadFoldResult?
    fun summarizeMixedFold(parentScopedId: String, children: List<RustFoldedNestedChild>): RustMixedFoldSummary?
    fun summarizeMixedFoldWithHostCounts(base: RustMixedFoldSummary, hostCounts: RustHostChildCounts): RustMixedFoldSummary?
    fun collectTurnThreadTargets(items: List<RustTurnThreadItemInput>): List<RustTurnThreadTarget>?
    fun keptTurnThreadResultPlace(
        threadId: String,
        item: RustTurnThreadItemInput,
    ): RustFfiOutcome<RustKeptThreadPlace?, Nothing>

    fun lookupTurnThreadCardPlace(
        threadId: String,
        host: String?,
        nodeId: String?,
        localNodeId: String?,
        knownMachines: List<RustKnownMachineEntry>,
        contextNodeId: String?,
    ): RustTurnThreadCardLookup?

    fun composerDetectCanonicalTrigger(
        text: String,
        cursorUtf16: Int,
        surface: RustComposerSurface,
    ): RustFfiOutcome<RustCanonicalTriggerMatch?, Nothing>

    fun composerIsCursorInMarkdownCode(text: String, cursorUtf16: Int): Boolean?
    fun composerIsCurrencyAmount(query: String): Boolean?
    fun composerParseMentionQuery(rawQuery: String): RustParsedMentionQuery?
    fun composerShouldFetchComputerUseTargets(rawQuery: String): Boolean?
    fun composerBareAtCategories(includeTab: Boolean): List<RustMentionCategoryItem>?
    fun composerReplaceCanonicalTrigger(
        text: String,
        rangeStartUtf16: Int,
        rangeEndUtf16: Int,
        insertion: String,
        appendSpace: Boolean,
        swallowTrailingSpace: Boolean,
    ): RustCanonicalTokenReplacement?

    fun composerSerializeFileLink(path: String): String?
    fun composerScoreTriggerText(
        rawQuery: String,
        primary: String,
        aliases: List<String>,
        description: String?,
        descriptionWeight: Double,
    ): RustFfiOutcome<Double?, Nothing>

    fun composerBuildSlashMenu(query: String, context: RustComposerSlashContext): List<RustComposerSlashMenuItem>?
    fun composerRouteSlashCommand(rawText: String, context: RustComposerSlashContext): RustComposerSlashRoute?
    fun composerCanonicalCapabilityUri(capability: RustComposerCapabilityKind): String?
    fun composerExpandCapabilityChips(text: String): String?
    fun composerPrepareMessageForSend(
        sendPath: RustComposerSendPath,
        text: String,
        records: List<RustComposerContextRecordInput>,
        options: RustComposerSendSerializeOptions,
    ): RustFfiOutcome<RustPreparedComposerMessage, RustComposerContextError>

    fun composerExtractGoatContextForDisplay(text: String): RustFfiOutcome<RustExtractedGoatContext?, Nothing>
    fun composerCollapseGoatContextForDraft(text: String): String?
    fun composerStripGoatContextEnvelope(text: String): String?
}
