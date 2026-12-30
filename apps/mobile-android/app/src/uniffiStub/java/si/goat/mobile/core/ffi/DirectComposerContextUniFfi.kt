package si.goat.mobile.core.ffi

import si.goat.mobile.features.threads.composer.ComposerInlineTokens

/**
 * For a JVM without the Rust library. An app never contains it. It holds no rule of the codec, so a message with a reference is
 * refused here. Tests of such a message need the library (native/goat-pen-rs/scripts/build-host-test-ffi.sh).
 */
internal object DirectComposerContextUniFfi : ComposerContextFfi {
    private val PLAIN_CAPABILITY = Regex("@(?:browser|computer|phone)", RegexOption.IGNORE_CASE)

    override fun decodeRecords(json: String): List<RustComposerContextRecordInput>? = null
    override fun encodeRecords(records: List<RustComposerContextRecordInput>): String? = null
    override fun linkPlainMentions(text: String, apps: List<RustComposerContextRecordInput>): String? =
        text.takeIf { apps.isEmpty() && !PLAIN_CAPABILITY.containsMatchIn(it) }

    override fun closedCodeRanges(text: String): List<Pair<Int, Int>> = ComposerInlineTokens.codeRanges(text)
    override fun formatReference(record: RustComposerContextRecordInput): String? = null
    override fun serializeTabLink(title: String, mentionId: String): String? = null
    override fun mentionId(prefix: String, seed: String): String = prefix + "_" + seed.hashCode().toUInt()
}
