package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiCanonicalMentionPrefix
import expo.modules.goatpenrs.core.FfiCanonicalTokenReplacement
import expo.modules.goatpenrs.core.FfiCanonicalTriggerKind
import expo.modules.goatpenrs.core.FfiCanonicalTriggerMatch
import expo.modules.goatpenrs.core.FfiComposerCapabilityKind
import expo.modules.goatpenrs.core.FfiComposerContextException
import expo.modules.goatpenrs.core.FfiComposerContextRecordInput
import expo.modules.goatpenrs.core.FfiComposerContextRecordKind
import expo.modules.goatpenrs.core.FfiComposerSendPath
import expo.modules.goatpenrs.core.FfiComposerSendSerializeOptions
import expo.modules.goatpenrs.core.FfiComposerSlashActionKind
import expo.modules.goatpenrs.core.FfiComposerSlashContext
import expo.modules.goatpenrs.core.FfiComposerSlashMenuItem
import expo.modules.goatpenrs.core.FfiComposerSlashRoute
import expo.modules.goatpenrs.core.FfiComposerSurface
import expo.modules.goatpenrs.core.FfiExtractedGoatContext
import expo.modules.goatpenrs.core.FfiFoldedNestedChild
import expo.modules.goatpenrs.core.FfiGoatThreadCallKind
import expo.modules.goatpenrs.core.FfiHostChildCounts
import expo.modules.goatpenrs.core.FfiKeptThreadPlace
import expo.modules.goatpenrs.core.FfiKnownMachineEntry
import expo.modules.goatpenrs.core.FfiLaunchChildState
import expo.modules.goatpenrs.core.FfiLaunchLift
import expo.modules.goatpenrs.core.FfiMentionCategoryItem
import expo.modules.goatpenrs.core.FfiMixedFoldSummary
import expo.modules.goatpenrs.core.FfiOrganizedParentMode
import expo.modules.goatpenrs.core.FfiParsedMentionQuery
import expo.modules.goatpenrs.core.FfiPreparedComposerMessage
import expo.modules.goatpenrs.core.FfiProviderSlashCommandInput
import expo.modules.goatpenrs.core.FfiSlashSkillInput
import expo.modules.goatpenrs.core.FfiSubagentOrigin
import expo.modules.goatpenrs.core.FfiThreadChildClassification
import expo.modules.goatpenrs.core.FfiThreadChildClassificationInput
import expo.modules.goatpenrs.core.FfiThreadChildKind
import expo.modules.goatpenrs.core.FfiThreadFoldNodeInput
import expo.modules.goatpenrs.core.FfiThreadFoldOptions
import expo.modules.goatpenrs.core.FfiThreadFoldResult
import expo.modules.goatpenrs.core.FfiTurnThreadCardLookup
import expo.modules.goatpenrs.core.FfiTurnThreadCardVia
import expo.modules.goatpenrs.core.FfiTurnThreadItemInput
import expo.modules.goatpenrs.core.FfiTurnThreadTarget

/** UniFFI record/enum mappers for `composer_subagent_ffi` (R-20C, R-20D). */
internal object DirectWave20ComposerSubagentMappers {
    fun mapThreadChildKind(v: FfiThreadChildKind): RustThreadChildKind = when (v) {
        FfiThreadChildKind.ROOT -> RustThreadChildKind.ROOT
        FfiThreadChildKind.SIDE_CHAT -> RustThreadChildKind.SIDE_CHAT
        FfiThreadChildKind.SUBAGENT -> RustThreadChildKind.SUBAGENT
        FfiThreadChildKind.LAUNCHED_SUBTHREAD -> RustThreadChildKind.LAUNCHED_SUBTHREAD
    }

    fun toFfiThreadChildKind(v: RustThreadChildKind): FfiThreadChildKind = when (v) {
        RustThreadChildKind.ROOT -> FfiThreadChildKind.ROOT
        RustThreadChildKind.SIDE_CHAT -> FfiThreadChildKind.SIDE_CHAT
        RustThreadChildKind.SUBAGENT -> FfiThreadChildKind.SUBAGENT
        RustThreadChildKind.LAUNCHED_SUBTHREAD -> FfiThreadChildKind.LAUNCHED_SUBTHREAD
    }

    fun mapSubagentOrigin(v: FfiSubagentOrigin): RustSubagentOrigin = when (v) {
        FfiSubagentOrigin.LOCAL_PARENT -> RustSubagentOrigin.LOCAL_PARENT
        FfiSubagentOrigin.LINEAGE_SUBAGENT -> RustSubagentOrigin.LINEAGE_SUBAGENT
        FfiSubagentOrigin.REMOTE_DELEGATED -> RustSubagentOrigin.REMOTE_DELEGATED
        FfiSubagentOrigin.PROVIDER_NATIVE -> RustSubagentOrigin.PROVIDER_NATIVE
    }

    fun toFfiSubagentOrigin(v: RustSubagentOrigin): FfiSubagentOrigin = when (v) {
        RustSubagentOrigin.LOCAL_PARENT -> FfiSubagentOrigin.LOCAL_PARENT
        RustSubagentOrigin.LINEAGE_SUBAGENT -> FfiSubagentOrigin.LINEAGE_SUBAGENT
        RustSubagentOrigin.REMOTE_DELEGATED -> FfiSubagentOrigin.REMOTE_DELEGATED
        RustSubagentOrigin.PROVIDER_NATIVE -> FfiSubagentOrigin.PROVIDER_NATIVE
    }

    fun toFfiOrganizedParentMode(v: RustOrganizedParentMode): FfiOrganizedParentMode = when (v) {
        RustOrganizedParentMode.UNSPECIFIED -> FfiOrganizedParentMode.UNSPECIFIED
        RustOrganizedParentMode.DETACHED -> FfiOrganizedParentMode.DETACHED
        RustOrganizedParentMode.PARENT -> FfiOrganizedParentMode.PARENT
    }

    fun toFfiThreadChildClassificationInput(v: RustThreadChildClassificationInput): FfiThreadChildClassificationInput = FfiThreadChildClassificationInput(
        threadId = v.threadId,
        parentThreadId = v.parentThreadId,
        lineageRelationship = v.lineageRelationship,
        sideChatOf = v.sideChatOf,
        launchedByKind = v.launchedByKind,
        launchedByVia = v.launchedByVia,
        launchedByThreadId = v.launchedByThreadId,
        launchedByEnvironmentId = v.launchedByEnvironmentId,
        isProviderNative = v.isProviderNative,
        isPinned = v.isPinned,
        organizedParentMode = toFfiOrganizedParentMode(v.organizedParentMode),
        organizedParentThreadId = v.organizedParentThreadId,
    )

    fun mapThreadChildClassification(v: FfiThreadChildClassification): RustThreadChildClassification = RustThreadChildClassification(
        kind = mapThreadChildKind(v.kind),
        subagentOrigin = v.subagentOrigin?.let(::mapSubagentOrigin),
        isRemoteDelegated = v.isRemoteDelegated,
        foldsUnderLauncherRow = v.foldsUnderLauncherRow,
        hiddenFromTopLevelList = v.hiddenFromTopLevelList,
        targetParentThreadId = v.targetParentThreadId,
        targetParentEnvironmentId = v.targetParentEnvironmentId,
    )

    fun mapLaunchChildState(v: FfiLaunchChildState): RustLaunchChildState = when (v) {
        FfiLaunchChildState.ATTENTION -> RustLaunchChildState.ATTENTION
        FfiLaunchChildState.WORKING -> RustLaunchChildState.WORKING
        FfiLaunchChildState.FINISHED -> RustLaunchChildState.FINISHED
    }

    fun toFfiLaunchChildState(v: RustLaunchChildState): FfiLaunchChildState = when (v) {
        RustLaunchChildState.ATTENTION -> FfiLaunchChildState.ATTENTION
        RustLaunchChildState.WORKING -> FfiLaunchChildState.WORKING
        RustLaunchChildState.FINISHED -> FfiLaunchChildState.FINISHED
    }

    fun mapLaunchLift(v: FfiLaunchLift): RustLaunchLift = when (v) {
        FfiLaunchLift.APPROVAL -> RustLaunchLift.APPROVAL
        FfiLaunchLift.INPUT -> RustLaunchLift.INPUT
        FfiLaunchLift.WORKING -> RustLaunchLift.WORKING
        FfiLaunchLift.UNSEEN -> RustLaunchLift.UNSEEN
    }

    fun toFfiLaunchLift(v: RustLaunchLift): FfiLaunchLift = when (v) {
        RustLaunchLift.APPROVAL -> FfiLaunchLift.APPROVAL
        RustLaunchLift.INPUT -> FfiLaunchLift.INPUT
        RustLaunchLift.WORKING -> FfiLaunchLift.WORKING
        RustLaunchLift.UNSEEN -> FfiLaunchLift.UNSEEN
    }

    fun toFfiThreadFoldNodeInput(v: RustThreadFoldNodeInput): FfiThreadFoldNodeInput = FfiThreadFoldNodeInput(
        scopedId = v.scopedId,
        rawThreadId = v.rawThreadId,
        machineId = v.machineId,
        classification = toFfiThreadChildClassificationInput(v.classification),
        isArchived = v.isArchived,
        isSnoozed = v.isSnoozed,
        isSettled = v.isSettled,
        hasPendingApproval = v.hasPendingApproval,
        hasPendingInput = v.hasPendingInput,
        hasChildAttention = v.hasChildAttention,
        isRunning = v.isRunning,
        isUnreadOrWoke = v.isUnreadOrWoke,
        updatedAtMs = v.updatedAtMs,
        hostChildRunning = v.hostChildRunning.toWave20UInt(),
        hostChildNeedsYou = v.hostChildNeedsYou.toWave20UInt(),
    )

    fun toFfiThreadFoldOptions(v: RustThreadFoldOptions): FfiThreadFoldOptions = FfiThreadFoldOptions(
        includeActiveLocalSubagents = v.includeActiveLocalSubagents,
        maxIndentDepth = v.maxIndentDepth.toWave20UInt(),
    )

    fun mapFoldedNestedChild(v: FfiFoldedNestedChild): RustFoldedNestedChild = RustFoldedNestedChild(
        scopedId = v.scopedId,
        parentScopedId = v.parentScopedId,
        rootScopedId = v.rootScopedId,
        kind = mapThreadChildKind(v.kind),
        subagentOrigin = v.subagentOrigin?.let(::mapSubagentOrigin),
        depth = v.depth.toWave20Int(),
        visualIndentDepth = v.visualIndentDepth.toWave20Int(),
        state = mapLaunchChildState(v.state),
        lift = v.lift?.let(::mapLaunchLift),
    )

    fun toFfiFoldedNestedChild(v: RustFoldedNestedChild): FfiFoldedNestedChild = FfiFoldedNestedChild(
        scopedId = v.scopedId,
        parentScopedId = v.parentScopedId,
        rootScopedId = v.rootScopedId,
        kind = toFfiThreadChildKind(v.kind),
        subagentOrigin = v.subagentOrigin?.let(::toFfiSubagentOrigin),
        depth = v.depth.toWave20UInt(),
        visualIndentDepth = v.visualIndentDepth.toWave20UInt(),
        state = toFfiLaunchChildState(v.state),
        lift = v.lift?.let(::toFfiLaunchLift),
    )

    fun mapMixedFoldSummary(v: FfiMixedFoldSummary): RustMixedFoldSummary = RustMixedFoldSummary(
        parentScopedId = v.parentScopedId,
        subthreadCount = v.subthreadCount.toWave20Int(),
        subagentCount = v.subagentCount.toWave20Int(),
        totalCount = v.totalCount.toWave20Int(),
        running = v.running.toWave20Int(),
        needsYou = v.needsYou.toWave20Int(),
        unseen = v.unseen.toWave20Int(),
        dots = v.dots.map(::mapLaunchChildState),
        summaryText = v.summaryText,
    )

    fun toFfiMixedFoldSummary(v: RustMixedFoldSummary): FfiMixedFoldSummary = FfiMixedFoldSummary(
        parentScopedId = v.parentScopedId,
        subthreadCount = v.subthreadCount.toWave20UInt(),
        subagentCount = v.subagentCount.toWave20UInt(),
        totalCount = v.totalCount.toWave20UInt(),
        running = v.running.toWave20UInt(),
        needsYou = v.needsYou.toWave20UInt(),
        unseen = v.unseen.toWave20UInt(),
        dots = v.dots.map(::toFfiLaunchChildState),
        summaryText = v.summaryText,
    )

    fun toFfiHostChildCounts(v: RustHostChildCounts): FfiHostChildCounts = FfiHostChildCounts(
        total = v.total.toWave20UInt(),
        running = v.running.toWave20UInt(),
        needsYou = v.needsYou.toWave20UInt(),
    )

    fun mapThreadFoldResult(v: FfiThreadFoldResult): RustThreadFoldResult = RustThreadFoldResult(
        rootScopedIds = v.rootScopedIds,
        nestedChildren = v.nestedChildren.map(::mapFoldedNestedChild),
        summaries = v.summaries.map(::mapMixedFoldSummary),
        stateById = v.stateById.mapValues { mapLaunchChildState(it.value) },
        liftByParentId = v.liftByParentId.mapValues { mapLaunchLift(it.value) },
        foldedUnseenIds = v.foldedUnseenIds,
        hiddenSubagentIds = v.hiddenSubagentIds,
        excludedIds = v.excludedIds,
    )

    fun mapGoatThreadCallKind(v: FfiGoatThreadCallKind): RustGoatThreadCallKind = when (v) {
        FfiGoatThreadCallKind.LAUNCH -> RustGoatThreadCallKind.LAUNCH
        FfiGoatThreadCallKind.CREATE_MANY -> RustGoatThreadCallKind.CREATE_MANY
        FfiGoatThreadCallKind.SSH_LAUNCH -> RustGoatThreadCallKind.SSH_LAUNCH
        FfiGoatThreadCallKind.TASK -> RustGoatThreadCallKind.TASK
        FfiGoatThreadCallKind.SEND -> RustGoatThreadCallKind.SEND
    }

    fun mapTurnThreadCardVia(v: FfiTurnThreadCardVia): RustTurnThreadCardVia = when (v) {
        FfiTurnThreadCardVia.LAUNCH -> RustTurnThreadCardVia.LAUNCH
        FfiTurnThreadCardVia.SEND -> RustTurnThreadCardVia.SEND
    }

    fun toFfiTurnThreadItemInput(v: RustTurnThreadItemInput): FfiTurnThreadItemInput = FfiTurnThreadItemInput(
        runId = v.runId,
        itemId = v.itemId,
        itemType = v.itemType,
        status = v.status,
        toolName = v.toolName,
        inputJson = v.inputJson,
        outputJson = v.outputJson,
        outputOmitted = v.outputOmitted,
        targetThreadId = v.targetThreadId,
        title = v.title,
        targetModel = v.targetModel,
        targetProviderInstanceId = v.targetProviderInstanceId,
        targetMachineName = v.targetMachineName,
        targetMachineNodeId = v.targetMachineNodeId,
        launchedVia = v.launchedVia,
    )

    fun mapTurnThreadTarget(v: FfiTurnThreadTarget): RustTurnThreadTarget = RustTurnThreadTarget(
        runId = v.runId,
        threadId = v.threadId,
        title = v.title,
        via = mapTurnThreadCardVia(v.via),
        callKind = v.callKind?.let(::mapGoatThreadCallKind),
        isSubagent = v.isSubagent,
        host = v.host,
        nodeId = v.nodeId,
        placed = v.placed,
        sourceItemId = v.sourceItemId,
        targetBotId = v.targetBotId,
        targetBotName = v.targetBotName,
        targetIsBot = v.targetIsBot,
        messagePreview = v.messagePreview,
        modelLabel = v.modelLabel,
        providerLabel = v.providerLabel,
    )

    fun toFfiKnownMachineEntry(v: RustKnownMachineEntry): FfiKnownMachineEntry = FfiKnownMachineEntry(
        nodeId = v.nodeId,
        name = v.name,
    )

    fun mapTurnThreadCardLookup(v: FfiTurnThreadCardLookup): RustTurnThreadCardLookup = RustTurnThreadCardLookup(
        threadId = v.threadId,
        machineNodeId = v.machineNodeId,
        machineName = v.machineName,
        ambiguous = v.ambiguous,
        unknownHost = v.unknownHost,
    )

    fun mapKeptThreadPlace(v: FfiKeptThreadPlace): RustKeptThreadPlace = RustKeptThreadPlace(
        host = v.host,
        nodeId = v.nodeId,
    )

    fun mapCanonicalTriggerKind(v: FfiCanonicalTriggerKind): RustCanonicalTriggerKind = when (v) {
        FfiCanonicalTriggerKind.MENTION -> RustCanonicalTriggerKind.MENTION
        FfiCanonicalTriggerKind.SKILL -> RustCanonicalTriggerKind.SKILL
        FfiCanonicalTriggerKind.SLASH_COMMAND -> RustCanonicalTriggerKind.SLASH_COMMAND
        FfiCanonicalTriggerKind.PULL_REQUEST -> RustCanonicalTriggerKind.PULL_REQUEST
    }

    fun mapCanonicalMentionPrefix(v: FfiCanonicalMentionPrefix): RustCanonicalMentionPrefix = when (v) {
        FfiCanonicalMentionPrefix.BOT -> RustCanonicalMentionPrefix.BOT
        FfiCanonicalMentionPrefix.CAPABILITY -> RustCanonicalMentionPrefix.CAPABILITY
        FfiCanonicalMentionPrefix.SKILL -> RustCanonicalMentionPrefix.SKILL
        FfiCanonicalMentionPrefix.APP -> RustCanonicalMentionPrefix.APP
        FfiCanonicalMentionPrefix.WINDOW -> RustCanonicalMentionPrefix.WINDOW
        FfiCanonicalMentionPrefix.FILE -> RustCanonicalMentionPrefix.FILE
        FfiCanonicalMentionPrefix.THREAD -> RustCanonicalMentionPrefix.THREAD
        FfiCanonicalMentionPrefix.TAB -> RustCanonicalMentionPrefix.TAB
    }

    fun toFfiComposerSurface(v: RustComposerSurface): FfiComposerSurface = when (v) {
        RustComposerSurface.THREAD -> FfiComposerSurface.THREAD
        RustComposerSurface.SIDE_CHAT -> FfiComposerSurface.SIDE_CHAT
        RustComposerSurface.NEW_TASK -> FfiComposerSurface.NEW_TASK
        RustComposerSurface.BOT_CHAT -> FfiComposerSurface.BOT_CHAT
    }

    fun mapParsedMentionQuery(v: FfiParsedMentionQuery): RustParsedMentionQuery = RustParsedMentionQuery(
        prefix = v.prefix?.let(::mapCanonicalMentionPrefix),
        query = v.query,
        rawQuery = v.rawQuery,
    )

    fun mapCanonicalTriggerMatch(v: FfiCanonicalTriggerMatch): RustCanonicalTriggerMatch = RustCanonicalTriggerMatch(
        kind = mapCanonicalTriggerKind(v.kind),
        query = v.query,
        rawQuery = v.rawQuery,
        mentionPrefix = v.mentionPrefix?.let(::mapCanonicalMentionPrefix),
        atMessageStart = v.atMessageStart,
        rangeStartUtf8 = v.rangeStartUtf8.toWave20Int(),
        rangeEndUtf8 = v.rangeEndUtf8.toWave20Int(),
        rangeStartUtf16 = v.rangeStartUtf16.toWave20Int(),
        rangeEndUtf16 = v.rangeEndUtf16.toWave20Int(),
    )

    fun mapCanonicalTokenReplacement(v: FfiCanonicalTokenReplacement): RustCanonicalTokenReplacement = RustCanonicalTokenReplacement(
        text = v.text,
        cursorUtf16 = v.cursorUtf16.toWave20Int(),
    )

    fun mapMentionCategoryItem(v: FfiMentionCategoryItem): RustMentionCategoryItem = RustMentionCategoryItem(
        id = v.id,
        prefix = mapCanonicalMentionPrefix(v.prefix),
        insertPrefix = v.insertPrefix,
        label = v.label,
        description = v.description,
    )

    fun toFfiProviderSlashCommandInput(v: RustProviderSlashCommandInput): FfiProviderSlashCommandInput = FfiProviderSlashCommandInput(
        name = v.name,
        description = v.description,
    )

    fun toFfiSlashSkillInput(v: RustSlashSkillInput): FfiSlashSkillInput = FfiSlashSkillInput(
        name = v.name,
        displayName = v.displayName,
        description = v.description,
        aliases = v.aliases,
    )

    fun toFfiComposerSlashContext(v: RustComposerSlashContext): FfiComposerSlashContext = FfiComposerSlashContext(
        surface = toFfiComposerSurface(v.surface),
        hasThread = v.hasThread,
        atMessageStart = v.atMessageStart,
        canOpenModel = v.canOpenModel,
        canOpenStatus = v.canOpenStatus,
        offersBoard = v.offersBoard,
        allowInteractionMode = v.allowInteractionMode,
        providerOffersPlan = v.providerOffersPlan,
        offersSideChat = v.offersSideChat,
        offersFork = v.offersFork,
        reservesFork = v.reservesFork,
        offersClear = v.offersClear,
        offersUsageLimits = v.offersUsageLimits,
        hasCompactableConversation = v.hasCompactableConversation,
        providerDriver = v.providerDriver,
        providerCommands = v.providerCommands.map(::toFfiProviderSlashCommandInput),
        skills = v.skills.map(::toFfiSlashSkillInput),
    )

    fun mapComposerSlashActionKind(v: FfiComposerSlashActionKind): RustComposerSlashActionKind = when (v) {
        FfiComposerSlashActionKind.OPEN_MODEL_PICKER -> RustComposerSlashActionKind.OPEN_MODEL_PICKER
        FfiComposerSlashActionKind.OPEN_STATUS -> RustComposerSlashActionKind.OPEN_STATUS
        FfiComposerSlashActionKind.OPEN_BOARD -> RustComposerSlashActionKind.OPEN_BOARD
        FfiComposerSlashActionKind.SET_PLAN_MODE -> RustComposerSlashActionKind.SET_PLAN_MODE
        FfiComposerSlashActionKind.SET_DEFAULT_MODE -> RustComposerSlashActionKind.SET_DEFAULT_MODE
        FfiComposerSlashActionKind.FORK -> RustComposerSlashActionKind.FORK
        FfiComposerSlashActionKind.CLEAR -> RustComposerSlashActionKind.CLEAR
        FfiComposerSlashActionKind.OPEN_USAGE_LIMITS -> RustComposerSlashActionKind.OPEN_USAGE_LIMITS
        FfiComposerSlashActionKind.INSERT_TEXT -> RustComposerSlashActionKind.INSERT_TEXT
        FfiComposerSlashActionKind.INSERT_SKILL -> RustComposerSlashActionKind.INSERT_SKILL
    }

    fun mapComposerSlashMenuItem(v: FfiComposerSlashMenuItem): RustComposerSlashMenuItem = RustComposerSlashMenuItem(
        id = v.id,
        section = v.section,
        name = v.name,
        label = v.label,
        description = v.description,
        action = mapComposerSlashActionKind(v.action),
        insertText = v.insertText,
        isProviderCommand = v.isProviderCommand,
    )

    fun mapComposerSlashRoute(v: FfiComposerSlashRoute): RustComposerSlashRoute = when (v) {
        is FfiComposerSlashRoute.PassThrough -> RustComposerSlashRoute.PassThrough(v.text)
        is FfiComposerSlashRoute.OpenSideChat -> RustComposerSlashRoute.OpenSideChat(v.prompt)
        is FfiComposerSlashRoute.OpenModelPicker -> RustComposerSlashRoute.OpenModelPicker(v.query)
        FfiComposerSlashRoute.OpenStatus -> RustComposerSlashRoute.OpenStatus
        FfiComposerSlashRoute.OpenBoard -> RustComposerSlashRoute.OpenBoard
        FfiComposerSlashRoute.SetPlanMode -> RustComposerSlashRoute.SetPlanMode
        FfiComposerSlashRoute.SetDefaultMode -> RustComposerSlashRoute.SetDefaultMode
        FfiComposerSlashRoute.ForkThread -> RustComposerSlashRoute.ForkThread
        FfiComposerSlashRoute.ClearSession -> RustComposerSlashRoute.ClearSession
        FfiComposerSlashRoute.OpenUsageLimits -> RustComposerSlashRoute.OpenUsageLimits
        is FfiComposerSlashRoute.ProviderCommand -> RustComposerSlashRoute.ProviderCommand(v.name, v.args, v.rawText)
    }

    fun mapComposerCapabilityKind(v: FfiComposerCapabilityKind): RustComposerCapabilityKind = when (v) {
        FfiComposerCapabilityKind.BROWSER -> RustComposerCapabilityKind.BROWSER
        FfiComposerCapabilityKind.COMPUTER_USE -> RustComposerCapabilityKind.COMPUTER_USE
        FfiComposerCapabilityKind.PHONE -> RustComposerCapabilityKind.PHONE
    }

    fun toFfiComposerCapabilityKind(v: RustComposerCapabilityKind): FfiComposerCapabilityKind = when (v) {
        RustComposerCapabilityKind.BROWSER -> FfiComposerCapabilityKind.BROWSER
        RustComposerCapabilityKind.COMPUTER_USE -> FfiComposerCapabilityKind.COMPUTER_USE
        RustComposerCapabilityKind.PHONE -> FfiComposerCapabilityKind.PHONE
    }

    fun toFfiComposerSendPath(v: RustComposerSendPath): FfiComposerSendPath = when (v) {
        RustComposerSendPath.SEND_INPUT -> FfiComposerSendPath.SEND_INPUT
        RustComposerSendPath.START_THREAD -> FfiComposerSendPath.START_THREAD
        RustComposerSendPath.CREATE_SIDE_CHAT -> FfiComposerSendPath.CREATE_SIDE_CHAT
        RustComposerSendPath.GOAT_BOT_SEND -> FfiComposerSendPath.GOAT_BOT_SEND
        RustComposerSendPath.REWIND_BRANCH -> FfiComposerSendPath.REWIND_BRANCH
    }

    fun toFfiComposerContextRecordKind(v: RustComposerContextRecordKind): FfiComposerContextRecordKind = when (v) {
        RustComposerContextRecordKind.TAB -> FfiComposerContextRecordKind.TAB
        RustComposerContextRecordKind.APP -> FfiComposerContextRecordKind.APP
        RustComposerContextRecordKind.WINDOW -> FfiComposerContextRecordKind.WINDOW
        RustComposerContextRecordKind.THREAD -> FfiComposerContextRecordKind.THREAD
        RustComposerContextRecordKind.BOT -> FfiComposerContextRecordKind.BOT
    }

    fun toFfiComposerContextRecordInput(v: RustComposerContextRecordInput): FfiComposerContextRecordInput = FfiComposerContextRecordInput(
        kind = toFfiComposerContextRecordKind(v.kind),
        mentionId = v.mentionId,
        primaryId = v.primaryId,
        secondaryId = v.secondaryId,
        label = v.label,
        secondaryLabel = v.secondaryLabel,
        url = v.url,
        browserInstanceId = v.browserInstanceId,
        machineNodeId = v.machineNodeId,
        machineName = v.machineName,
        alwaysAttach = v.alwaysAttach,
        botId = v.botId,
        botName = v.botName,
    )

    fun toFfiComposerSendSerializeOptions(v: RustComposerSendSerializeOptions): FfiComposerSendSerializeOptions = FfiComposerSendSerializeOptions(
        structuredRecords = v.structuredRecords,
        keepThreadLinks = v.keepThreadLinks,
        targetEnvironmentId = v.targetEnvironmentId,
    )

    fun mapError(v: FfiComposerContextException): RustComposerContextError = when (v) {
        is FfiComposerContextException.TooManyRecords -> RustComposerContextError.TooManyRecords(v.count.toWave20Int(), v.max.toWave20Int())
        is FfiComposerContextException.MultipleBotTargets -> RustComposerContextError.MultipleBotTargets
        is FfiComposerContextException.InvalidField -> RustComposerContextError.InvalidField(v.field, v.reason)
        is FfiComposerContextException.InternalException -> RustComposerContextError.InternalError
    }

    fun mapPreparedComposerMessage(v: FfiPreparedComposerMessage): RustPreparedComposerMessage = RustPreparedComposerMessage(
        text = v.text,
        contextRecordsJson = v.contextRecordsJson,
        contextRecordCount = v.contextRecordCount.toWave20Int(),
        capabilities = v.capabilities.map(::mapComposerCapabilityKind),
        hasRemoteThreadContext = v.hasRemoteThreadContext,
        remoteThreadMachineNames = v.remoteThreadMachineNames,
        botTargetId = v.botTargetId,
        strippedRecordCount = v.strippedRecordCount.toWave20Int(),
    )

    fun mapExtractedGoatContext(v: FfiExtractedGoatContext): RustExtractedGoatContext = RustExtractedGoatContext(
        text = v.text,
        capabilities = v.capabilities.map(::mapComposerCapabilityKind),
    )
}
