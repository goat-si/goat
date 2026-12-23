package si.goat.mobile.features.prs.ui

import android.content.res.Resources
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.R

/**
 * Localizes pull request copy at render time. The pull request logic files produce the same English sentences as
 * React Native, so each sentence is looked up by its English pattern ("b25_pr_source") and rendered from the
 * phone's language ("b25_pr_text", same order). Text without a pattern, such as a branch name, is returned as is.
 *
 * In a source pattern "{0}" is copied verbatim and "{0*}" is itself app copy that gets translated.
 */
class PullRequestTranslator(source: List<String>, target: List<String>) : (String) -> String {
    private class Pattern(val regex: Regex, val template: String, val translated: Set<Int>, val order: List<Int>, val start: Int, val literal: Int)

    private val exact = HashMap<String, String>()
    private val patterns: List<Pattern>

    init {
        require(source.size == target.size) { "Pull request copy is out of step: ${source.size} != ${target.size}" }
        val parsed = ArrayList<Pattern>()
        source.zip(target).forEach { (raw, text) ->
            val from = normalize(raw)
            val slots = SLOT.findAll(from).toList()
            if (slots.isEmpty()) {
                exact[from] = text
            } else {
                val regex = StringBuilder()
                var end = 0
                slots.forEach { slot ->
                    regex.append(Regex.escape(from.substring(end, slot.range.first))).append("(.+?)")
                    end = slot.range.last + 1
                }
                regex.append(Regex.escape(from.substring(end)))
                parsed += Pattern(
                    regex = Regex(regex.toString(), RegexOption.DOT_MATCHES_ALL),
                    template = text,
                    translated = slots.filter { it.groupValues[2] == "*" }.map { it.groupValues[1].toInt() }.toSet(),
                    order = slots.map { it.groupValues[1].toInt() },
                    start = slots.first().range.first,
                    literal = SLOT.replace(from, "").length,
                )
            }
        }
        // A pattern that names how the text starts comes first, so a title at the end of it cannot pick another one. Then the most
        // specific sentence wins over a short pattern such as "{0} of {1}".
        patterns = parsed.sortedWith(compareByDescending<Pattern> { it.start }.thenByDescending { it.literal })
    }

    /** [text] when it is one whole phrase of the app. For text that may come from the computer, where a pattern could hit by chance. */
    fun phrase(text: String): String = exact[normalize(text)] ?: text

    override fun invoke(text: String): String {
        val key = normalize(text)
        exact[key]?.let { return it }
        for (pattern in patterns) {
            val match = pattern.regex.matchEntire(key) ?: continue
            val values = pattern.order.withIndex().associate { (group, index) ->
                val value = match.groupValues[group + 1]
                index to if (index in pattern.translated) invoke(value) else value
            }
            return SLOT.replace(pattern.template) { values.getValue(it.groupValues[1].toInt()) }
        }
        return text
    }

    companion object {
        private val SLOT = Regex("\\{(\\d)(\\*?)\\}")

        @Volatile private var cached: Pair<String, PullRequestTranslator>? = null

        private fun normalize(text: String) = text.replace('\u2019', '\'')

        fun from(resources: Resources): PullRequestTranslator {
            val language = resources.configuration.locales.toLanguageTags()
            cached?.takeIf { it.first == language }?.let { return it.second }
            return PullRequestTranslator(
                resources.getStringArray(R.array.b25_pr_source).toList(),
                resources.getStringArray(R.array.b25_pr_text).toList(),
            ).also { cached = language to it }
        }
    }
}

@Composable
internal fun pullRequestTranslator(): PullRequestTranslator {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration) { PullRequestTranslator.from(context.resources) }
}
