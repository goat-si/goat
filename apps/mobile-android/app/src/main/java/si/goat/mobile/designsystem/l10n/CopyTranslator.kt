package si.goat.mobile.designsystem.l10n

import android.content.res.Configuration
import java.util.Locale
import android.content.res.Resources
import androidx.annotation.ArrayRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.R

/**
 * Localizes app copy at render time. The logic files keep canonical English sentences, so each sentence is looked up
 * by its English pattern ("b25_pr_source", "b29_copy_source", "b30_picker_source") and rendered from the phone's language
 * ("b25_pr_text", "b29_copy_text", "b30_picker_text", same order). Text without a pattern, such as a branch name, is returned as is.
 *
 * Threads have a table of their own ([threads]: "b31_thread_source", "b31_thread_text"), so their short words stay out of other pages.
 *
 * In a source pattern "{0}" is copied verbatim, "{0*}" is itself app copy that gets translated, and "{0#}" is only a number.
 */
class CopyTranslator(source: List<String>, target: List<String>) : (String) -> String {
    private class Pattern(shape: String, val template: String, val translated: Set<Int>, val order: List<Int>, val start: Int, val literal: Int, val opening: String, val sentence: Boolean) {
        val regex by lazy(LazyThreadSafetyMode.NONE) { Regex(shape, RegexOption.DOT_MATCHES_ALL) }
    }

    /** The phone reads the app in English, so there is nothing to translate. */
    val isSource: Boolean = source == target

    private val exact = HashMap<String, String>()
    private val patterns: List<Pattern>

    init {
        require(source.size == target.size) { "App copy is out of step: ${source.size} != ${target.size}" }
        val parsed = ArrayList<Pattern>()
        source.zip(target).forEach { (raw, text) ->
            val from = normalize(raw)
            val slots = SLOT.findAll(from).toList()
            if (slots.isEmpty()) {
                exact[from] = text
            } else {
                val words = WORD.findAll(SLOT.replace(from, " ")).count()
                val regex = StringBuilder()
                var end = 0
                slots.forEach { slot ->
                    regex.append(Regex.escape(from.substring(end, slot.range.first))).append(if (slot.groupValues[2] == "#") NUMBER else "(.+?)")
                    end = slot.range.last + 1
                }
                regex.append(Regex.escape(from.substring(end)))
                parsed += Pattern(
                    shape = regex.toString(),
                    template = text,
                    translated = slots.filter { it.groupValues[2] == "*" }.map { it.groupValues[1].toInt() }.toSet(),
                    order = slots.map { it.groupValues[1].toInt() },
                    start = slots.first().range.first,
                    literal = SLOT.replace(from, "").length,
                    opening = from.substring(0, slots.first().range.first),
                    sentence = words >= 5 || (words >= 3 && (from.last() in ".?!" || ": {" in from)),
                )
            }
        }
        // A pattern that names how the text starts comes first, so a title at the end of it cannot pick another one. Then the most
        // specific sentence wins over a short pattern such as "{0} of {1}".
        patterns = parsed.sortedWith(compareByDescending<Pattern> { it.start }.thenByDescending { it.literal })
    }

    /** [text] when it is one whole phrase of the app, for a word that may also be a name. */
    fun phrase(text: String): String = exact[normalize(text)] ?: text

    /**
     * For a message that either the app or the computer wrote. Only a whole phrase or a full sentence of the app is
     * translated. A short pattern such as "Open {0*}" could match the words of the computer by chance.
     */
    fun message(text: String): String = translate(text, sentencesOnly = true)

    override fun invoke(text: String): String = translate(text, sentencesOnly = false)

    private fun translate(text: String, sentencesOnly: Boolean): String {
        val key = normalize(text)
        exact[key]?.let { return it }
        for (pattern in patterns) {
            if (sentencesOnly && !pattern.sentence) continue
            if (!key.startsWith(pattern.opening)) continue
            val match = pattern.regex.matchEntire(key) ?: continue
            val values = pattern.order.withIndex().associate { (group, index) ->
                // The key has the same length as the text, which keeps the apostrophes a person typed.
                val value = match.groups[group + 1]!!.range.let(text::substring)
                index to if (index in pattern.translated) translate(value, sentencesOnly) else value
            }
            return SLOT.replace(pattern.template) { values.getValue(it.groupValues[1].toInt()) }
        }
        return text
    }

    companion object {
        private val SLOT = Regex("\\{(\\d)([*#]?)\\}")
        private val WORD = Regex("[A-Za-z']+")
        private const val NUMBER = "(\\d[\\d.,'\u00A0\u202F]*[KMB+]?)"

        private val SOURCES = listOf(R.array.b25_pr_source, R.array.b29_copy_source, R.array.b30_picker_source, R.array.b33_l7_start_source)
        private val TEXTS = listOf(R.array.b25_pr_text, R.array.b29_copy_text, R.array.b30_picker_text, R.array.b33_l7_start_text)

        @Volatile private var cached: Pair<String, CopyTranslator>? = null
        @Volatile private var cachedThreads: Pair<String, CopyTranslator>? = null
        private val cachedTables = ConcurrentHashMap<Int, Pair<String, CopyTranslator>>()

        private fun normalize(text: String) = text.replace('\u2019', '\'')

        fun from(resources: Resources): CopyTranslator {
            val language = resources.configuration.locales.toLanguageTags()
            cached?.takeIf { it.first == language }?.let { return it.second }
            return CopyTranslator(
                SOURCES.flatMap { resources.getStringArray(it).asList() },
                TEXTS.flatMap { resources.getStringArray(it).asList() },
            ).also { cached = language to it }
        }

        /** The copy of threads, queues and composer menus. */
        fun threads(resources: Resources): CopyTranslator {
            val language = resources.configuration.locales.toLanguageTags()
            cachedThreads?.takeIf { it.first == language }?.let { return it.second }
            return CopyTranslator(
                resources.getStringArray(R.array.b31_thread_source).asList(),
                resources.getStringArray(R.array.b31_thread_text).asList(),
            ).also { cachedThreads = language to it }
        }

        /**
         * A table of its own ("<name>_source", "<name>_text"), for copy whose short patterns, such as "{0*} and {1*}",
         * must not reach the words of other pages or of the computer.
         */
        fun table(resources: Resources, @ArrayRes source: Int, @ArrayRes text: Int): CopyTranslator {
            val language = resources.configuration.locales.toLanguageTags()
            cachedTables[source]?.takeIf { it.first == language }?.let { return it.second }
            return CopyTranslator(resources.getStringArray(source).asList(), resources.getStringArray(text).asList())
                .also { cachedTables[source] = language to it }
        }
    }
}

/** The [CopyTranslator] of the phone's language. Unknown text, such as a name or a message of the computer, comes back as is. */
@Composable
internal fun appCopy(): CopyTranslator {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration) { CopyTranslator.from(context.resources) }
}

/** The [CopyTranslator] of threads, queues and composer menus. */
@Composable
internal fun threadCopy(): CopyTranslator {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration) { CopyTranslator.threads(context.resources) }
}

@Composable
private fun copyTable(@ArrayRes source: Int, @ArrayRes text: Int): CopyTranslator {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration, source) { CopyTranslator.table(context.resources, source, text) }
}

/** The working, running and waiting words of the floating capsule of a thread. */
@Composable
internal fun capsuleStatusCopy(): CopyTranslator = copyTable(R.array.l10n_capsule_status_source, R.array.l10n_capsule_status_text)

/** What the capsule says when Stop fails. The reason the computer gave stays whole. */
@Composable
internal fun capsuleStopCopy(): CopyTranslator = copyTable(R.array.l10n_capsule_stop_source, R.array.l10n_capsule_stop_text)

/** The review of changed files and its comment sheet. */
@Composable
internal fun diffCopy(): CopyTranslator = copyTable(R.array.l10n_diff_source, R.array.l10n_diff_text)

/** The file browser, the photo picker and the voice keys. */
@Composable
internal fun filesCopy(): CopyTranslator = copyTable(R.array.l10n_files_source, R.array.l10n_files_text)

/** The approval and proposal cards of a bot. */
@Composable
internal fun botApprovalCopy(): CopyTranslator = copyTable(R.array.l10n_bot_approval_source, R.array.l10n_bot_approval_text)

/** The language of this configuration, or of the phone when it names none. */
internal val Configuration.firstLocale: Locale get() = locales[0] ?: Locale.getDefault()
