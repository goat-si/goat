package si.goat.mobile.core.ffi

/**
 * Compile-time stub seam used only when the generated UniFFI bindings are absent (headless CI).
 * Release builds compile `src/uniffiDirect/java` instead.
 */
internal object DirectWave20ComposerSubagentUniFfi : Wave20ComposerSubagentFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    override fun classifyThreadChild(input: RustThreadChildClassificationInput): RustThreadChildClassification? = null
    override fun foldNestedThreadTree(nodes: List<RustThreadFoldNodeInput>, options: RustThreadFoldOptions): RustThreadFoldResult? = null
    override fun summarizeMixedFold(parentScopedId: String, children: List<RustFoldedNestedChild>): RustMixedFoldSummary? = null
    override fun summarizeMixedFoldWithHostCounts(base: RustMixedFoldSummary, hostCounts: RustHostChildCounts): RustMixedFoldSummary? = null
    override fun collectTurnThreadTargets(items: List<RustTurnThreadItemInput>): List<RustTurnThreadTarget>? = null
    override fun keptTurnThreadResultPlace(
        threadId: String,
        item: RustTurnThreadItemInput,
    ): RustFfiOutcome<RustKeptThreadPlace?, Nothing> = RustFfiOutcome.Unavailable

    override fun lookupTurnThreadCardPlace(
        threadId: String,
        host: String?,
        nodeId: String?,
        localNodeId: String?,
        knownMachines: List<RustKnownMachineEntry>,
        contextNodeId: String?,
    ): RustTurnThreadCardLookup? = null

    override fun composerDetectCanonicalTrigger(
        text: String,
        cursorUtf16: Int,
        surface: RustComposerSurface,
    ): RustFfiOutcome<RustCanonicalTriggerMatch?, Nothing> = RustFfiOutcome.Unavailable

    override fun composerIsCursorInMarkdownCode(text: String, cursorUtf16: Int): Boolean? = null
    override fun composerIsCurrencyAmount(query: String): Boolean? = null
    override fun composerParseMentionQuery(rawQuery: String): RustParsedMentionQuery? = null
    override fun composerShouldFetchComputerUseTargets(rawQuery: String): Boolean? = null
    override fun composerBareAtCategories(includeTab: Boolean): List<RustMentionCategoryItem>? = null
    override fun composerReplaceCanonicalTrigger(
        text: String,
        rangeStartUtf16: Int,
        rangeEndUtf16: Int,
        insertion: String,
        appendSpace: Boolean,
        swallowTrailingSpace: Boolean,
    ): RustCanonicalTokenReplacement? = null

    override fun composerSerializeFileLink(path: String): String? = null
    override fun composerScoreTriggerText(
        rawQuery: String,
        primary: String,
        aliases: List<String>,
        description: String?,
        descriptionWeight: Double,
    ): RustFfiOutcome<Double?, Nothing> = RustFfiOutcome.Unavailable

    override fun composerBuildSlashMenu(query: String, context: RustComposerSlashContext): List<RustComposerSlashMenuItem>? = null
    override fun composerRouteSlashCommand(rawText: String, context: RustComposerSlashContext): RustComposerSlashRoute? = null
    override fun composerCanonicalCapabilityUri(capability: RustComposerCapabilityKind): String? = null
    override fun composerExpandCapabilityChips(text: String): String? = null
    override fun composerPrepareMessageForSend(
        sendPath: RustComposerSendPath,
        text: String,
        records: List<RustComposerContextRecordInput>,
        options: RustComposerSendSerializeOptions,
    ): RustFfiOutcome<RustPreparedComposerMessage, RustComposerContextError> = RustFfiOutcome.Unavailable

    override fun composerExtractGoatContextForDisplay(text: String): RustFfiOutcome<RustExtractedGoatContext?, Nothing> = RustFfiOutcome.Unavailable
    override fun composerCollapseGoatContextForDraft(text: String): String? = null
    override fun composerStripGoatContextEnvelope(text: String): String? = null
}
