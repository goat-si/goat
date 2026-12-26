package si.goat.mobile.features.threads

/** What an agent asks and what it explains, each once. Both as the computer sent them, see [askedBeside]. */
internal fun askText(summary: String, context: String): String =
    listOfNotNull(if (context.isBlank()) summary else askedBeside(summary, context), context).map(String::trim).filter(String::isNotEmpty).joinToString("\n\n")

/** Whether the person may not see all of a question. It can be answered all the same. A question of its own, unlike a summary, is never cut. */
internal fun isAskCut(summary: String, context: String, hasQuestions: Boolean): Boolean =
    isContextCut(context) || !hasQuestions && mayBeCutSummary(summary) && !contextHasAll(summary, context)

/** What is left of [context] beside [questions], which the card shows itself. */
internal fun contextBeside(questions: List<String>, context: String): String? {
    val said = context.trim()
    val first = questions.firstOrNull().orEmpty().trim()
    val rest = if (first.isNotEmpty() && beginsWith(said, first)) said.removePrefix(first).trim() else said
    return rest.takeIf { it.isNotEmpty() && it !in questions }
}

/** "Shipping costs rise" does not begin with "Ship". */
internal fun beginsWith(text: String, start: String): Boolean =
    text.startsWith(start) && text.getOrNull(start.length)?.isLetterOrDigit() != true
