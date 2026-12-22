package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiComposerContextException
import expo.modules.goatpenrs.core.classifyThreadChild as nativeClassifyThreadChild
import expo.modules.goatpenrs.core.collectTurnThreadTargets as nativeCollectTurnThreadTargets
import expo.modules.goatpenrs.core.composerBareAtCategories as nativeComposerBareAtCategories
import expo.modules.goatpenrs.core.composerBuildSlashMenu as nativeComposerBuildSlashMenu
import expo.modules.goatpenrs.core.composerCanonicalCapabilityUri as nativeComposerCanonicalCapabilityUri
import expo.modules.goatpenrs.core.composerCollapseGoatContextForDraft as nativeComposerCollapseGoatContextForDraft
import expo.modules.goatpenrs.core.composerDetectCanonicalTrigger as nativeComposerDetectCanonicalTrigger
import expo.modules.goatpenrs.core.composerExpandCapabilityChips as nativeComposerExpandCapabilityChips
import expo.modules.goatpenrs.core.composerExtractGoatContextForDisplay as nativeComposerExtractGoatContextForDisplay
import expo.modules.goatpenrs.core.composerIsCurrencyAmount as nativeComposerIsCurrencyAmount
import expo.modules.goatpenrs.core.composerIsCursorInMarkdownCode as nativeComposerIsCursorInMarkdownCode
import expo.modules.goatpenrs.core.composerParseMentionQuery as nativeComposerParseMentionQuery
import expo.modules.goatpenrs.core.composerPrepareMessageForSend as nativeComposerPrepareMessageForSend
import expo.modules.goatpenrs.core.composerReplaceCanonicalTrigger as nativeComposerReplaceCanonicalTrigger
import expo.modules.goatpenrs.core.composerRouteSlashCommand as nativeComposerRouteSlashCommand
import expo.modules.goatpenrs.core.composerScoreTriggerText as nativeComposerScoreTriggerText
import expo.modules.goatpenrs.core.composerSerializeFileLink as nativeComposerSerializeFileLink
import expo.modules.goatpenrs.core.composerShouldFetchComputerUseTargets as nativeComposerShouldFetchComputerUseTargets
import expo.modules.goatpenrs.core.composerStripGoatContextEnvelope as nativeComposerStripGoatContextEnvelope
import expo.modules.goatpenrs.core.foldNestedThreadTree as nativeFoldNestedThreadTree
import expo.modules.goatpenrs.core.keptTurnThreadResultPlace as nativeKeptTurnThreadResultPlace
import expo.modules.goatpenrs.core.lookupTurnThreadCardPlace as nativeLookupTurnThreadCardPlace
import expo.modules.goatpenrs.core.summarizeMixedFold as nativeSummarizeMixedFold
import expo.modules.goatpenrs.core.summarizeMixedFoldWithHostCounts as nativeSummarizeMixedFoldWithHostCounts

/**
 * Direct UniFFI adapter (no reflection) for `composer_subagent_ffi`: R-20C child folding and R-20D composer.
 * A missing native library surfaces as null or [RustFfiOutcome.Unavailable]; typed Rust errors as [RustFfiOutcome.Rejected].
 */
internal object DirectWave20ComposerSubagentUniFfi : Wave20ComposerSubagentFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    override fun classifyThreadChild(input: RustThreadChildClassificationInput): RustThreadChildClassification? =
        orNull {
            m.mapThreadChildClassification(nativeClassifyThreadChild(m.toFfiThreadChildClassificationInput(input)))
        }

    override fun foldNestedThreadTree(nodes: List<RustThreadFoldNodeInput>, options: RustThreadFoldOptions): RustThreadFoldResult? =
        orNull {
            m.mapThreadFoldResult(nativeFoldNestedThreadTree(
                nodes.map(m::toFfiThreadFoldNodeInput),
                m.toFfiThreadFoldOptions(options),
            ))
        }

    override fun summarizeMixedFold(parentScopedId: String, children: List<RustFoldedNestedChild>): RustMixedFoldSummary? =
        orNull {
            m.mapMixedFoldSummary(nativeSummarizeMixedFold(parentScopedId, children.map(m::toFfiFoldedNestedChild)))
        }

    override fun summarizeMixedFoldWithHostCounts(base: RustMixedFoldSummary, hostCounts: RustHostChildCounts): RustMixedFoldSummary? =
        orNull {
            m.mapMixedFoldSummary(nativeSummarizeMixedFoldWithHostCounts(
                m.toFfiMixedFoldSummary(base),
                m.toFfiHostChildCounts(hostCounts),
            ))
        }

    override fun collectTurnThreadTargets(items: List<RustTurnThreadItemInput>): List<RustTurnThreadTarget>? =
        orNull { nativeCollectTurnThreadTargets(items.map(m::toFfiTurnThreadItemInput)).map(m::mapTurnThreadTarget) }

    override fun keptTurnThreadResultPlace(
        threadId: String,
        item: RustTurnThreadItemInput,
    ): RustFfiOutcome<RustKeptThreadPlace?, Nothing> = optional {
        nativeKeptTurnThreadResultPlace(threadId, m.toFfiTurnThreadItemInput(item))?.let(m::mapKeptThreadPlace)
    }

    override fun lookupTurnThreadCardPlace(
        threadId: String,
        host: String?,
        nodeId: String?,
        localNodeId: String?,
        knownMachines: List<RustKnownMachineEntry>,
        contextNodeId: String?,
    ): RustTurnThreadCardLookup? = orNull {
        m.mapTurnThreadCardLookup(nativeLookupTurnThreadCardPlace(
            threadId,
            host,
            nodeId,
            localNodeId,
            knownMachines.map(m::toFfiKnownMachineEntry),
            contextNodeId,
        ))
    }

    override fun composerDetectCanonicalTrigger(
        text: String,
        cursorUtf16: Int,
        surface: RustComposerSurface,
    ): RustFfiOutcome<RustCanonicalTriggerMatch?, Nothing> = optional {
        nativeComposerDetectCanonicalTrigger(
            text,
            cursorUtf16.toWave20UInt(),
            m.toFfiComposerSurface(surface),
        )?.let(m::mapCanonicalTriggerMatch)
    }

    override fun composerIsCursorInMarkdownCode(text: String, cursorUtf16: Int): Boolean? =
        orNull { nativeComposerIsCursorInMarkdownCode(text, cursorUtf16.toWave20UInt()) }

    override fun composerIsCurrencyAmount(query: String): Boolean? = orNull { nativeComposerIsCurrencyAmount(query) }

    override fun composerParseMentionQuery(rawQuery: String): RustParsedMentionQuery? =
        orNull { m.mapParsedMentionQuery(nativeComposerParseMentionQuery(rawQuery)) }

    override fun composerShouldFetchComputerUseTargets(rawQuery: String): Boolean? =
        orNull { nativeComposerShouldFetchComputerUseTargets(rawQuery) }

    override fun composerBareAtCategories(includeTab: Boolean): List<RustMentionCategoryItem>? =
        orNull { nativeComposerBareAtCategories(includeTab).map(m::mapMentionCategoryItem) }

    override fun composerReplaceCanonicalTrigger(
        text: String,
        rangeStartUtf16: Int,
        rangeEndUtf16: Int,
        insertion: String,
        appendSpace: Boolean,
        swallowTrailingSpace: Boolean,
    ): RustCanonicalTokenReplacement? = orNull {
        m.mapCanonicalTokenReplacement(nativeComposerReplaceCanonicalTrigger(
            text,
            rangeStartUtf16.toWave20UInt(),
            rangeEndUtf16.toWave20UInt(),
            insertion,
            appendSpace,
            swallowTrailingSpace,
        ))
    }

    override fun composerSerializeFileLink(path: String): String? = orNull { nativeComposerSerializeFileLink(path) }

    override fun composerScoreTriggerText(
        rawQuery: String,
        primary: String,
        aliases: List<String>,
        description: String?,
        descriptionWeight: Double,
    ): RustFfiOutcome<Double?, Nothing> =
        optional { nativeComposerScoreTriggerText(rawQuery, primary, aliases, description, descriptionWeight) }

    override fun composerBuildSlashMenu(query: String, context: RustComposerSlashContext): List<RustComposerSlashMenuItem>? =
        orNull {
            nativeComposerBuildSlashMenu(query, m.toFfiComposerSlashContext(context)).map(m::mapComposerSlashMenuItem)
        }

    override fun composerRouteSlashCommand(rawText: String, context: RustComposerSlashContext): RustComposerSlashRoute? =
        orNull {
            m.mapComposerSlashRoute(nativeComposerRouteSlashCommand(rawText, m.toFfiComposerSlashContext(context)))
        }

    override fun composerCanonicalCapabilityUri(capability: RustComposerCapabilityKind): String? =
        orNull { nativeComposerCanonicalCapabilityUri(m.toFfiComposerCapabilityKind(capability)) }

    override fun composerExpandCapabilityChips(text: String): String? =
        orNull { nativeComposerExpandCapabilityChips(text) }

    override fun composerPrepareMessageForSend(
        sendPath: RustComposerSendPath,
        text: String,
        records: List<RustComposerContextRecordInput>,
        options: RustComposerSendSerializeOptions,
    ): RustFfiOutcome<RustPreparedComposerMessage, RustComposerContextError> = outcome {
        m.mapPreparedComposerMessage(nativeComposerPrepareMessageForSend(
            m.toFfiComposerSendPath(sendPath),
            text,
            records.map(m::toFfiComposerContextRecordInput),
            m.toFfiComposerSendSerializeOptions(options),
        ))
    }

    override fun composerExtractGoatContextForDisplay(text: String): RustFfiOutcome<RustExtractedGoatContext?, Nothing> =
        optional { nativeComposerExtractGoatContextForDisplay(text)?.let(m::mapExtractedGoatContext) }

    override fun composerCollapseGoatContextForDraft(text: String): String? =
        orNull { nativeComposerCollapseGoatContextForDraft(text) }

    override fun composerStripGoatContextEnvelope(text: String): String? =
        orNull { nativeComposerStripGoatContextEnvelope(text) }
}

private val m = DirectWave20ComposerSubagentMappers

private inline fun <T> outcome(block: () -> T): RustFfiOutcome<T, RustComposerContextError> =
    try {
        RustFfiOutcome.Ok(block())
    } catch (_: LinkageError) {
        RustFfiOutcome.Unavailable
    } catch (e: FfiComposerContextException) {
        RustFfiOutcome.Rejected(m.mapError(e))
    }

private inline fun <T> optional(block: () -> T): RustFfiOutcome<T?, Nothing> =
    try { RustFfiOutcome.Ok(block()) } catch (_: LinkageError) { RustFfiOutcome.Unavailable }

private inline fun <T : Any> orNull(block: () -> T): T? =
    try { block() } catch (_: LinkageError) { null }
