package si.goat.mobile.features.devtools.terminal

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.issues.issueProjects
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.terminal.TerminalTap

data class TerminalLink(val start: Int, val end: Int, val url: String)

private val TERMINAL_LINK = Regex("""https?://[^\s<>"'`│┃║]+""", RegexOption.IGNORE_CASE)

/** Web links in one line of plain terminal text. Closing punctuation of the sentence around a link is not part of it. */
fun findTerminalLinks(text: String): List<TerminalLink> =
    TERMINAL_LINK.findAll(text).mapNotNull { match ->
        var url = match.value
        while (url.isNotEmpty()) {
            val last = url.last()
            val opener = when (last) { ')' -> '('; ']' -> '['; '}' -> '{'; else -> null }
            val trims = last in ".,;:!?" || (opener != null && url.count { it == last } > url.count { it == opener })
            if (!trims) break
            url = url.dropLast(1)
        }
        if (url.substringAfter("://", "").isEmpty()) null
        else TerminalLink(match.range.first, match.range.first + url.length, url)
    }.toList()

/** A web address to open. [hidden] when the text on screen does not show it, so the person sees it before it opens. */
internal data class TerminalOpenableLink(val url: String, val hidden: Boolean)

/** The web link under a tap: the one the program attached to the text (OSC 8), else one written out in the line. */
internal fun TerminalTap.openableLink(): TerminalOpenableLink? {
    val written = findTerminalLinks(line).firstOrNull { index in it.start until it.end }?.url
    val attached = link?.takeIf { url -> findTerminalLinks(url).singleOrNull()?.let { it.start == 0 } == true }
    // A program can also attach other addresses, such as file://. Nothing on this phone opens those.
    val url = attached ?: written ?: return null
    return TerminalOpenableLink(url, hidden = url != written)
}

private val FORGE_ITEM = Regex(
    """^https?://(?:www\.)?([^/?#@]+)/([^?#]+?)/(?:-/)?(pull|merge_requests|issues)/(\d+)(?:[/?#].*)?$""",
    RegexOption.IGNORE_CASE,
)

/**
 * The screen of this app that shows [url]: a pull request, merge request or issue whose repository belongs to a project
 * the person has, first on the computer of the terminal. Null for any other address, which the browser opens.
 */
internal fun terminalLinkRoute(url: String, catalog: NewTaskCatalog, environmentId: String?): GoatRoute? {
    val (host, repository, kind, digits) = FORGE_ITEM.find(url)?.destructured ?: return null
    val number = digits.toIntOrNull()?.takeIf { it > 0 } ?: return null
    val matches = issueProjects(catalog).filter { it.repositoryKey.equals("$host/$repository", ignoreCase = true) }
    val project = matches.firstOrNull { it.environmentId == environmentId } ?: matches.firstOrNull() ?: return null
    return if (kind.equals("issues", ignoreCase = true)) {
        GoatRoute.IssueDetail(project.environmentId, project.id, host.lowercase(), repository, number)
    } else {
        GoatRoute.PullRequest(project.environmentId, project.id, repository, number, host.lowercase(), url)
    }
}

/** Shows the whole address before it opens, for a link whose text on screen says something else. */
@Composable
internal fun TerminalLinkDialog(url: String, onOpen: () -> Unit, onCopy: () -> Unit, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(stringResource(R.string.b25_a4_link_title), color = colors.foreground) },
        text = { Text(url, style = GoatTokens.MonoStyle, color = colors.foregroundMuted) },
        confirmButton = { TextButton(onClick = onOpen) { Text(stringResource(R.string.b25_a4_open), color = colors.foreground) } },
        dismissButton = { TextButton(onClick = onCopy) { Text(stringResource(R.string.action_copy), color = colors.foreground) } },
    )
}
