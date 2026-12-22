package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** A link or a file path in a message, for "Copy link" and "Copy path". */
data class ThreadMessageLink(val target: String, val isPath: Boolean)

object ThreadMessageLinks {
    private const val MAX_LINKS = 12
    private val MARKDOWN_LINK = Regex("""\[[^\]\n]*]\(<?([^)\s>]+)>?\)""")
    private val BARE_URL = Regex("""https?://[^\s<>"'`]+""")
    private val INLINE_CODE = Regex("""`([^`\n]+)`""")
    private val FILE_PATH = Regex("""^(?:~?/|\./|\.\./|[A-Za-z]:[\\/])?[\w.@+-]+(?:[\\/][\w.@+-]+)*\.[A-Za-z][A-Za-z0-9]{0,9}(?::\d+)?$""")
    private val INTERNAL = setOf("goat-context", "t3-context", "app")

    fun of(markdown: String): List<ThreadMessageLink> {
        val links = LinkedHashMap<String, ThreadMessageLink>()
        fun add(raw: String, codePath: Boolean = false) {
            val target = raw.trim().trimEnd('.', ',', ';', ':', '!', '?')
            val scheme = target.substringBefore(':', "").lowercase()
            val isUrl = target.startsWith("http://") || target.startsWith("https://") || target.startsWith("mailto:")
            if (target.isEmpty() || scheme in INTERNAL || target.startsWith("#")) return
            if (isUrl) links.putIfAbsent(target, ThreadMessageLink(target, isPath = false))
            else if (FILE_PATH.matches(target) && (!codePath || '/' in target || '\\' in target)) links.putIfAbsent(target, ThreadMessageLink(target, isPath = true))
        }
        MARKDOWN_LINK.findAll(markdown).forEach { add(it.groupValues[1]) }
        BARE_URL.findAll(MARKDOWN_LINK.replace(markdown, " ")).forEach { match -> add(match.value.trimUnbalancedParen()) }
        INLINE_CODE.findAll(markdown).forEach { add(it.groupValues[1], codePath = true) }
        return links.values.take(MAX_LINKS)
    }

    private fun String.trimUnbalancedParen(): String = if (endsWith(')') && count { it == ')' } > count { it == '(' }) dropLast(1) else this
}

@Composable
internal fun ThreadMessageLinkRow(link: ThreadMessageLink, onCopy: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button, onClick = onCopy)
            .padding(start = 54.dp, end = 20.dp, top = 8.dp, bottom = 8.dp).testTag("thread-message-copy-link"),
    ) {
        Text(
            stringResource(if (link.isPath) R.string.b22t_copy_path else R.string.b22t_copy_link),
            style = MaterialTheme.typography.bodyLarge, color = GoatTheme.colors.foreground,
        )
        Text(
            link.target, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}
