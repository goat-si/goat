package si.goat.mobile.features.threads.composer

interface ComposerReference {
    val kind: String
    val contextId: String
    val screenshotContextId: String?
}

data class ComposerInsertion<R : ComposerReference>(
    val text: String = "",
    val records: List<R> = emptyList(),
)

/** packages/contracts/src/composerContext.ts:346. All kinds share the limit. */
internal const val COMPOSER_CONTEXT_MAX_RECORDS = 200

/** packages/shared/src/composerContextReferences.ts:37-46,165-195. */
internal val contextLink = Regex(
    """!?\[[^\[\]\n]{0,512}]\((?:goat|t3)-context://v1/[a-z][a-z0-9-]{0,39}/([A-Za-z0-9_-]{1,128})\)""",
)

/** apps/mobile/src/lib/composerContext.ts:200-215 and state/use-composer-drafts.ts:308-314.
 * The last payload wins for each id. A preview annotation can also retain its screenshot.
 */
internal fun <R : ComposerReference> referencedComposer(text: String, records: List<R>): ComposerInsertion<R> {
    if (records.isEmpty()) return ComposerInsertion(text)
    val ids = contextLink.findAll(text).mapTo(mutableSetOf()) { it.groupValues[1] }
    val unique = records.associateBy { it.contextId }.values
    for (record in unique) {
        if (record.kind == "preview-annotation" && record.contextId in ids) {
            record.screenshotContextId?.let { ids.add(it) }
        }
    }
    return ComposerInsertion(text, unique.filter { it.contextId in ids })
}
