package si.goat.mobile.features.bots

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.ThreadLinkTarget
import si.goat.mobile.features.richcontent.markdown.canOpenThreadLink
import si.goat.mobile.features.richcontent.markdown.openInAppMarkdownLink
import si.goat.mobile.features.richcontent.markdown.parseThreadLinkHref
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

internal enum class ForgeLinkKind { PULL_REQUEST, ISSUE }

/** A pull request, merge request or issue address on GitHub, GitLab or a server of the same kind. */
internal data class ForgeLink(val kind: ForgeLinkKind, val host: String, val repository: String, val number: Int) {
    /** The key a project's repository goes by (ThreadProjectLabel.repositoryGroupingKey). */
    val repositoryKey: String get() = "$host/$repository".lowercase(Locale.ROOT)
}

private val FORGE_LINK = Regex(
    """^https?://(?:www\.)?([A-Za-z0-9.-]+(?::\d{1,5})?)/([^\s?#]+?)/(?:-/)?(pull|merge_requests|issues)/(\d{1,9})(?:[/?#]\S*)?$""",
    RegexOption.IGNORE_CASE,
)

internal fun parseForgeLink(url: String): ForgeLink? {
    val (host, repository, kind, digits) = FORGE_LINK.find(url.trim())?.destructured ?: return null
    if ('/' !in repository || repository.split('/').any { it.isEmpty() || it == "." || it == ".." }) return null
    val number = digits.toIntOrNull()?.takeIf { it > 0 } ?: return null
    return ForgeLink(if (kind.equals("issues", ignoreCase = true)) ForgeLinkKind.ISSUE else ForgeLinkKind.PULL_REQUEST, host.lowercase(Locale.ROOT), repository, number)
}

/** The page of the app for [url], or null when no project of this computer has the repository. */
internal fun forgeLinkRoute(url: String, environmentId: String?, repositories: Map<String, String>): GoatRoute? {
    val link = parseForgeLink(url) ?: return null
    val environment = environmentId?.takeIf { it.isNotBlank() } ?: return null
    val projectId = repositories[link.repositoryKey] ?: return null
    return when (link.kind) {
        ForgeLinkKind.PULL_REQUEST -> GoatRoute.PullRequest(environment, projectId, link.repository, link.number)
        ForgeLinkKind.ISSUE -> GoatRoute.IssueDetail(environment, projectId, link.host, link.repository, link.number)
    }
}

/** The new-task catalog leaves the key out, so this reads the project records behind it. */
internal fun botRepositories(runtime: LiveGoatCoreClientRuntime, environmentId: String?): Map<String, String> {
    val projects = environmentId?.let(runtime.frames::projectsForEnvironment).orEmpty()
    return buildMap {
        // An archived project counts only when no other has the repository.
        for (project in projects.sortedBy { it.archived }) project.repositoryKey?.let { putIfAbsent(it.lowercase(Locale.ROOT), project.id) }
    }
}

/** Opens the links of a bot chat: a thread, pull request or issue in the app, everything else in the browser. */
internal class BotLinkOpener(
    private val navigator: GoatNavigator,
    private val context: Context,
    private val scope: RichContentScope?,
    private val environmentId: String?,
    private val repositories: Map<String, String>,
    private val onFailed: (String) -> Unit,
) {
    fun canOpen(href: String): Boolean {
        val threadId = parseThreadLinkHref(href) ?: return isWeb(href)
        return scope != null && navigator.canOpenThreadLink(threadId, scope.environmentId)
    }

    /** True when the app has a page for [url] and shows it. Fits RichContentScope's hook for web links in replies. */
    fun openInApp(url: String): Boolean {
        val route = forgeLinkRoute(url, environmentId, repositories) ?: return false
        return navigator.canDraw(route) && navigator.push(route)
    }

    fun open(href: String) {
        if (!isWeb(href)) {
            openInAppMarkdownLink(navigator, scope, href) { target ->
                onFailed(context.getString(if (target == ThreadLinkTarget.Ambiguous) R.string.rich_thread_link_ambiguous else R.string.rich_thread_link_unplaced))
            }
            return
        }
        if (openInApp(href)) return
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(href)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: ActivityNotFoundException) {
            onFailed(context.getString(R.string.b25_link_failed))
        }
    }

    private fun isWeb(href: String) = href.startsWith("https://", ignoreCase = true) || href.startsWith("http://", ignoreCase = true)
}

internal val LocalBotLinks = staticCompositionLocalOf<BotLinkOpener?> { null }

@Composable
internal fun ProvideBotLinks(viewModel: GoatBotFullViewModel, content: @Composable () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val scope = LocalRichContentScope.current
    val environmentId = state.snapshot?.environmentId
    val repositories = state.snapshot?.repositories.orEmpty()
    val opener = remember(navigator, context, scope, environmentId, repositories, viewModel) {
        BotLinkOpener(navigator, context, scope, environmentId, repositories, viewModel::showActionError)
    }
    CompositionLocalProvider(LocalBotLinks provides opener, content = content)
}
