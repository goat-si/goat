package si.goat.mobile.core.ffi

/**
 * The context records and links of a composer (composer_subagent_ffi/context_wire.rs). Implemented by DirectComposerContextUniFfi in
 * src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it). Null means that Rust gave nothing or is not there.
 */
interface ComposerContextFfi {
    /** Reads a saved record list. Rows this version cannot read are left out. */
    fun decodeRecords(json: String): List<RustComposerContextRecordInput>?
    fun encodeRecords(records: List<RustComposerContextRecordInput>): String?

    /** Turns a typed @browser, @computer or @phone and the @Name of a picked app into links. */
    fun linkPlainMentions(text: String, apps: List<RustComposerContextRecordInput>): String?

    /** Start and end of the closed code fences and code spans, in UTF-16 units. */
    fun closedCodeRanges(text: String): List<Pair<Int, Int>>
    fun formatReference(record: RustComposerContextRecordInput): String?
    fun serializeTabLink(title: String, mentionId: String): String?
    fun mentionId(prefix: String, seed: String): String
}
