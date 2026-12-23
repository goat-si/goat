package si.goat.mobile.features.devtools.terminal

import android.content.Context
import android.net.Uri
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.issues.issueProjects
import si.goat.mobile.features.richcontent.LoopbackTarget
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.terminal.TerminalTap
import java.net.InetAddress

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

/** Pages of this app that connect another computer or answer for the person. Any program can print a link to one. */
private val NEVER_FROM_A_TERMINAL = setOf(
    GoatRouteName.Pair, GoatRouteName.ConnectionsNew, GoatRouteName.SettingsEnvironmentNew, GoatRouteName.GitConfirm, GoatRouteName.Decisions,
)

/** Whether Android would hand [url] back to this app, and the app would open one of those pages for it. */
internal fun isTerminalLinkRefused(url: String): Boolean {
    // The site sends an http address on to https.
    val https = url.trim().let { if (it.startsWith("http://", ignoreCase = true)) "https://" + it.substring("http://".length) else it }
    val route = when (val link = GoatDeepLink.parseHttpsAppLink(https)) {
        is GoatDeepLink.Route -> link.route
        is GoatDeepLink.Detail -> link.route
        is GoatDeepLink.SettingsPage -> link.page
        is GoatDeepLink.Draft -> link.then
        is GoatDeepLink.Tab, GoatDeepLink.SettingsTab, null -> null
    }
    return route?.name in NEVER_FROM_A_TERMINAL
}

/** Browsers also read a link with too few or too many slashes. */
private val WEB_AUTHORITY = Regex("""^https?:[/\\]*([^/?#\\]*)""", RegexOption.IGNORE_CASE)

/** The host and port in [url] when they name the computer itself, in any spelling a browser accepts. */
internal fun loopbackAuthority(url: String): String? {
    val authority = WEB_AUTHORITY.find(url.trim())?.groupValues?.get(1)?.let(Uri::decode)?.substringAfterLast('@') ?: return null
    if (authority.startsWith("[")) {
        // In brackets it can only be an address, so nothing is looked up.
        val address = runCatching { InetAddress.getByName(authority.substringBefore(']') + "]") }.getOrNull()
        return authority.takeIf { address != null && (address.isLoopbackAddress || address.isAnyLocalAddress) }
    }
    val host = authority.substringBefore(':').trimEnd('.').lowercase()
    return authority.takeIf { host == "localhost" || host.endsWith(".localhost") || isLoopbackV4(host) }
}

/** 127.0.0.1 and 0.0.0.0, also as 127.1, 0x7f.1 or 2130706433. */
private fun isLoopbackV4(host: String): Boolean {
    val parts = host.split('.').map { part ->
        when {
            part.startsWith("0x") -> part.drop(2).ifEmpty { "0" }.toLongOrNull(16)
            part.length > 1 && part.startsWith("0") -> part.toLongOrNull(8)
            else -> part.toLongOrNull()
        } ?: return false
    }
    if (parts.size > 4 || parts.any { it < 0L }) return false
    // The last part fills all bytes that are left.
    val first = if (parts.size == 1) parts[0] shr 24 else parts[0]
    return first == 127L || parts.all { it == 0L }
}

/**
 * Opens a link of a terminal on the computer [environmentId]: in this app, or in the browser. `localhost` there is that
 * computer and never this phone. Returns what to tell the person when it does not open.
 */
internal fun openTerminalLink(
    url: String,
    client: GoatCoreClient,
    environmentId: String?,
    navigator: GoatNavigator?,
    context: Context,
    browser: UriHandler,
): String? {
    if (isTerminalLinkRefused(url)) return context.getString(R.string.b26_terminal_link_refused)
    val route = terminalLinkRoute(url, client.newTaskCatalog.value, environmentId)?.takeIf { navigator?.canDraw(it) == true }
    if (route != null && navigator != null) return if (navigator.push(route)) null else context.getString(R.string.b25_a4_link_failed)
    var address = url
    loopbackAuthority(url)?.let { there ->
        val scope = (client as? GoatRichContentHost)?.let { RichContentScope(it, environmentId.orEmpty(), threadId = null, machineLabel = "") }
        when (val target = scope?.let { RichContentWebLinks.loopback(it, url) }) {
            is LoopbackTarget.Reachable -> address = target.url
            is LoopbackTarget.OnlyThere, null -> {
                val computer = client.workspace.value.hosts.firstOrNull { it.id == environmentId }?.name ?: context.getString(R.string.b26_that_computer)
                return context.getString(R.string.b25_localhost_elsewhere, there, computer)
            }
        }
    }
    return if (runCatching { browser.openUri(address) }.isSuccess) null else context.getString(R.string.b25_a4_link_failed)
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
