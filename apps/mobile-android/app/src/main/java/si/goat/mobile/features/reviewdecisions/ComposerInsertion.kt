package si.goat.mobile.features.reviewdecisions

/** apps/mobile/src/state/use-composer-drafts.ts:269-318 and packages/contracts/src/composerContext.ts:190-200. */
data class ComposerContextRecord(
    val kind: String,
    val contextId: String,
    val label: String,
    val screenshotContextId: String? = null,
    val sectionId: String? = null,
    val sectionTitle: String? = null,
    val filePath: String? = null,
    val startIndex: Int? = null,
    val endIndex: Int? = null,
    val rangeLabel: String? = null,
    val text: String? = null,
    val diff: String? = null,
    val fenceLanguage: String? = null,
)

data class ComposerInsertion(
    val text: String = "",
    val records: List<ComposerContextRecord> = emptyList(),
    val attachments: List<ReviewCommentImageAttachment> = emptyList(),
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
internal fun referencedComposer(text: String, records: List<ComposerContextRecord>): ComposerInsertion {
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

/** packages/shared/src/composerContextLegacy.ts:239-256 and composerContextReferences.ts:94-114.
 * Build the record directly so comment text containing markup stays data.
 */
internal fun ReviewCommentTarget.contextRecord(comment: String): ComposerContextRecord {
    val range = ReviewCommentFormat.rangeLabel(this)
    val basename = filePath.substringAfterLast('/').substringAfterLast('\\')
    val label = "$basename $range".replace(Regex("""[\[\]\\\s]+"""), " ").trim().take(200)
        .dropLastWhile { it.isHighSurrogate() }
    return ComposerContextRecord(
        kind = "review-comment",
        contextId = java.util.UUID.randomUUID().toString(),
        label = label,
        sectionId = sectionId,
        sectionTitle = sectionTitle.trim().ifEmpty { "Review" },
        filePath = filePath,
        startIndex = minOf(startIndex, endIndex),
        endIndex = maxOf(startIndex, endIndex),
        rangeLabel = range,
        text = comment.trim(),
        diff = ReviewCommentFormat.selectedDiff(this),
        fenceLanguage = "diff",
    )
}

/** packages/shared/src/composerContextLegacySend.ts:9-26. Resolve only structured review links. */
internal fun ComposerInsertion.expandedReviewText(end: Int = text.length): String {
    val byId = records.associateBy { it.contextId }
    return contextLink.replace(text.take(end)) { match ->
        val record = byId[match.groupValues[1]]
        if (record?.kind == "review-comment" && record.filePath != null && record.sectionId != null) {
            ReviewCommentFormat.formatContext(record)
        } else match.value
    }
}
