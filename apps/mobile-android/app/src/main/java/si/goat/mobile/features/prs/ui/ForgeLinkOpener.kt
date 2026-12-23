package si.goat.mobile.features.prs.ui

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ForgeLinks
import si.goat.mobile.features.prs.data.PullRequestAnchorRequests
import si.goat.mobile.features.prs.detail.openExternalUrl
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

/** Opens a link inside pull request or issue text. Null outside [ProvideForgeLinks], where links go to the browser. */
internal val LocalForgeLinkOpener = staticCompositionLocalOf<((String) -> Unit)?> { null }

/** Lets the text in [content] open pull requests and issues in the app; other web links go to the browser. */
@Composable
internal fun ProvideForgeLinks(coreClient: GoatCoreClient, environmentId: String, projectId: String, content: @Composable () -> Unit) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val opener = remember(coreClient, environmentId, projectId, navigator, context) {
        { url: String -> openForgeLink(url, environmentId, projectId, coreClient, navigator, context) }
    }
    CompositionLocalProvider(LocalForgeLinkOpener provides opener, content = content)
}

private val OUTSIDE_SCHEMES = listOf("https://", "http://", "mailto:")

private fun openForgeLink(
    url: String,
    environmentId: String,
    projectId: String,
    coreClient: GoatCoreClient,
    navigator: GoatNavigator,
    context: Context,
) {
    val route = ForgeLinks.route(url, environmentId, projectId, coreClient.newTaskCatalog.value.projects)
    if (route == null || !navigator.canDraw(route)) {
        if (OUTSIDE_SCHEMES.any { url.startsWith(it, ignoreCase = true) }) openExternalUrl(context, url)
        return
    }
    if (route is GoatRoute.PullRequest) PullRequestAnchorRequests.offer(route, url)
    // A link to a place in the pull request that is already open moves to it instead of opening it again.
    if (navigator.topRoute != route) navigator.push(route)
}
