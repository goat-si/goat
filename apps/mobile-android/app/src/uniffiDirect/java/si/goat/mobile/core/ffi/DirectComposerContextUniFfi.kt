package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiComposerContextException
import expo.modules.goatpenrs.core.FfiComposerContextRecordInput
import expo.modules.goatpenrs.core.FfiComposerContextRecordKind
import expo.modules.goatpenrs.core.composerClosedCodeRanges as nativeComposerClosedCodeRanges
import expo.modules.goatpenrs.core.composerContextMentionId as nativeComposerContextMentionId
import expo.modules.goatpenrs.core.composerDecodeContextRecords as nativeComposerDecodeContextRecords
import expo.modules.goatpenrs.core.composerEncodeContextRecords as nativeComposerEncodeContextRecords
import expo.modules.goatpenrs.core.composerFormatContextReference as nativeComposerFormatContextReference
import expo.modules.goatpenrs.core.composerLinkPlainMentions as nativeComposerLinkPlainMentions
import expo.modules.goatpenrs.core.composerSerializeTabLink as nativeComposerSerializeTabLink

/** composer_subagent_ffi/context_wire.rs through the generated bindings. */
internal object DirectComposerContextUniFfi : ComposerContextFfi {
    override fun decodeRecords(json: String): List<RustComposerContextRecordInput>? =
        try { nativeComposerDecodeContextRecords(json).map(::fromFfi) } catch (_: FfiComposerContextException) { null }

    override fun encodeRecords(records: List<RustComposerContextRecordInput>): String? =
        try { nativeComposerEncodeContextRecords(records.map(::toFfi)) } catch (_: FfiComposerContextException) { null }

    override fun linkPlainMentions(text: String, apps: List<RustComposerContextRecordInput>): String? =
        nativeComposerLinkPlainMentions(text, apps.map(::toFfi))

    override fun closedCodeRanges(text: String): List<Pair<Int, Int>> =
        nativeComposerClosedCodeRanges(text).map { it.start.toInt() to it.end.toInt() }

    override fun formatReference(record: RustComposerContextRecordInput): String? = nativeComposerFormatContextReference(toFfi(record))
    override fun serializeTabLink(title: String, mentionId: String): String? = nativeComposerSerializeTabLink(title, mentionId)
    override fun mentionId(prefix: String, seed: String): String = nativeComposerContextMentionId(prefix, seed)

    private fun toFfi(record: RustComposerContextRecordInput) = DirectWave20ComposerSubagentMappers.toFfiComposerContextRecordInput(record)

    private fun fromFfi(record: FfiComposerContextRecordInput) = RustComposerContextRecordInput(
        kind = when (record.kind) {
            FfiComposerContextRecordKind.TAB -> RustComposerContextRecordKind.TAB
            FfiComposerContextRecordKind.APP -> RustComposerContextRecordKind.APP
            FfiComposerContextRecordKind.WINDOW -> RustComposerContextRecordKind.WINDOW
            FfiComposerContextRecordKind.THREAD -> RustComposerContextRecordKind.THREAD
            FfiComposerContextRecordKind.BOT -> RustComposerContextRecordKind.BOT
        },
        mentionId = record.mentionId, primaryId = record.primaryId, secondaryId = record.secondaryId, label = record.label,
        secondaryLabel = record.secondaryLabel, url = record.url, browserInstanceId = record.browserInstanceId,
        machineNodeId = record.machineNodeId, machineName = record.machineName, alwaysAttach = record.alwaysAttach,
        botId = record.botId, botName = record.botName,
    )
}
