package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import si.goat.mobile.core.ffi.DirectComposerContextUniFfi
import si.goat.mobile.core.ffi.DirectWave20ComposerSubagentUniFfi
import si.goat.mobile.core.ffi.RustComposerContextRecordInput
import si.goat.mobile.core.ffi.RustComposerContextRecordKind
import si.goat.mobile.core.ffi.RustComposerSendPath
import si.goat.mobile.core.ffi.RustComposerSendSerializeOptions
import si.goat.mobile.core.ffi.RustFfiOutcome

/** What the host gets for a draft. */
class PreparedComposerWirePayload(val text: String, val contextRecords: JSONArray)

/** GoatBotFullViewModel.kt calls [ComposerContextWire] by this name. */
internal typealias ComposerContextWireCodec = ComposerContextWire

/** The references of a message on their way to the host. The rules are in Rust (composer_subagent_ffi/context_wire.rs). */
internal object ComposerContextWire {
    const val MAX_RECORDS = 32
    const val REFUSED = "The references in this message could not be prepared. Your message is still in the draft."
    private val rust = DirectComposerContextUniFfi

    /**
     * The text and records of a message to [target]. [records] are the rows the person picked; a record goes out when the text still
     * names it. Null when Rust refuses the message, which then must not be sent.
     */
    fun prepare(
        text: String, records: List<ComposerContextWireRecord>, path: RustComposerSendPath, target: String?,
    ): PreparedComposerWirePayload? {
        if ("](" !in text && records.none { it is ComposerContextWireRecord.Bot }) return PreparedComposerWirePayload(text, JSONArray())
        val isThreadMessage = path == RustComposerSendPath.SEND_INPUT || path == RustComposerSendPath.CREATE_SIDE_CHAT
        val named = if (isThreadMessage) records.filter { isNamed(it, text) } else records
        val prepared = DirectWave20ComposerSubagentUniFfi.composerPrepareMessageForSend(
            path, text, named.map { it.toCore() },
            RustComposerSendSerializeOptions(structuredRecords = true, keepThreadLinks = !isThreadMessage, targetEnvironmentId = target),
        )
        return (prepared as? RustFfiOutcome.Ok)?.value?.let { PreparedComposerWirePayload(it.text, JSONArray(it.contextRecordsJson)) }
    }

    /** A thread message names a thread's machine in the link, so a link without one means a thread of this computer. */
    private fun isNamed(record: ComposerContextWireRecord, text: String): Boolean {
        if ((record as? ComposerContextWireRecord.Thread)?.machine == null) return true
        return rust.formatReference(record.toCore())?.substringAfterLast("](")?.let { "](" + it in text } == true
    }

    /**
     * The text of an edited or waiting message: its capabilities written for the agent. Its other links are in their sent form.
     * Null without the Rust library, and then the message must not be sent.
     */
    fun expandCapabilities(text: String): String? =
        if ("](capability:" !in text && "](goat-context://" !in text) text else DirectWave20ComposerSubagentUniFfi.composerExpandCapabilityChips(text)

    /** [expandCapabilities] for a message that [prepare] already took, so the library is there. */
    fun expandCapabilityMentionsForSend(text: String): String = checkNotNull(expandCapabilities(text)) { "Capability links need the Rust library." }

    /** A new task's composer writes picked apps and capabilities as plain "@Name". Null when this build cannot read them. */
    fun linkPlainMentions(text: String, records: List<ComposerContextWireRecord>): String? =
        if ('@' !in text) text else rust.linkPlainMentions(text, records.filterIsInstance<ComposerContextWireRecord.App>().map { it.toCore() })

    /** What a picked row puts in the draft. A target no link can hold is only its name. */
    fun link(record: ComposerContextWireRecord): String {
        val shown = record.withPlainName()
        val link = if (shown is ComposerContextWireRecord.Tab) rust.serializeTabLink(shown.title.orEmpty(), shown.mentionId) else rust.formatReference(shown.toCore())
        return (link ?: shown.toCore().label ?: shown.mentionId) + " "
    }

    fun mentionId(prefix: String, seed: String): String = rust.mentionId(prefix, seed)

    fun decode(saved: JSONArray?): List<ComposerContextWireRecord> =
        if (saved == null || saved.length() == 0) emptyList() else rust.decodeRecords(saved.toString()).orEmpty().map(::recordOf)

    fun encode(records: List<ComposerContextWireRecord>): JSONArray = JSONArray(rust.encodeRecords(records.map { it.toCore() }) ?: "[]")

    /** Code stays as written: a link in it is an example. */
    fun replaceOutsideCode(text: String, transform: (String) -> String): String {
        if ('`' !in text && "~~~" !in text) return transform(text)
        val out = StringBuilder(text.length)
        var cursor = 0
        for ((start, end) in rust.closedCodeRanges(text)) {
            if (start > cursor) out.append(transform(text.substring(cursor, start)))
            out.append(text, start, end)
            cursor = end
        }
        if (cursor < text.length) out.append(transform(text.substring(cursor)))
        return out.toString()
    }

    /** A backtick in a name would make the link look like code to the editor. */
    private fun ComposerContextWireRecord.withPlainName(): ComposerContextWireRecord {
        fun String.plain() = replace('`', '\'')
        return when (this) {
            is ComposerContextWireRecord.App -> copy(name = name?.plain())
            is ComposerContextWireRecord.Window -> copy(appName = appName?.plain(), windowTitle = windowTitle?.plain())
            is ComposerContextWireRecord.Tab -> copy(title = title?.plain())
            is ComposerContextWireRecord.Thread -> copy(title = title?.plain(), botName = botName?.plain())
            is ComposerContextWireRecord.Bot -> copy(name = name?.plain())
        }
    }

    private fun ComposerContextWireRecord.toCore(): RustComposerContextRecordInput = when (this) {
        is ComposerContextWireRecord.Tab -> RustComposerContextRecordInput(
            RustComposerContextRecordKind.TAB, mentionId, tabId, secondaryId = environmentId, label = title, url = url,
            browserInstanceId = browserInstanceId, alwaysAttach = false,
        )
        is ComposerContextWireRecord.App ->
            RustComposerContextRecordInput(RustComposerContextRecordKind.APP, mentionId, appBundleId, label = name, alwaysAttach = false)
        is ComposerContextWireRecord.Window -> RustComposerContextRecordInput(
            RustComposerContextRecordKind.WINDOW, mentionId, windowId, secondaryId = appBundleId, label = windowTitle, secondaryLabel = appName,
            alwaysAttach = false,
        )
        is ComposerContextWireRecord.Thread -> RustComposerContextRecordInput(
            RustComposerContextRecordKind.THREAD, mentionId, threadId, label = title, machineNodeId = machine?.nodeId, machineName = machine?.name,
            alwaysAttach = false, botId = botId, botName = botName,
        )
        // The recipient of a message. No link names it.
        is ComposerContextWireRecord.Bot ->
            RustComposerContextRecordInput(RustComposerContextRecordKind.BOT, mentionId, botId, label = name, alwaysAttach = true)
    }

    fun recordOf(record: RustComposerContextRecordInput): ComposerContextWireRecord = when (record.kind) {
        RustComposerContextRecordKind.TAB ->
            ComposerContextWireRecord.Tab(record.mentionId, record.primaryId, record.label, record.url, record.secondaryId, record.browserInstanceId)
        RustComposerContextRecordKind.APP -> ComposerContextWireRecord.App(record.mentionId, record.primaryId, record.label)
        RustComposerContextRecordKind.WINDOW ->
            ComposerContextWireRecord.Window(record.mentionId, record.secondaryId.orEmpty(), record.primaryId, record.secondaryLabel, record.label)
        RustComposerContextRecordKind.THREAD -> ComposerContextWireRecord.Thread(
            record.mentionId, record.primaryId, record.label, record.machineNodeId?.let { ComposerMachineRef(it, record.machineName ?: it) },
            record.botId, record.botName,
        )
        RustComposerContextRecordKind.BOT -> ComposerContextWireRecord.Bot(record.mentionId, record.primaryId, record.label)
    }
}
