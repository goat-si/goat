package si.goat.mobile.features.bots

import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.os.Bundle
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.navigation.LocalGoatNavigator

/** The client whose computers know the repositories, for Markdown outside a bot chat. */
internal val LocalMarkdownClient = staticCompositionLocalOf<GoatCoreClient?> { null }

/**
 * Offers a web address to [openInApp] before it leaves for the browser. The Markdown renderer opens addresses with the context it
 * finds and has no hook of its own for them yet. Everything else goes to the real context.
 */
private class LinkRoutingContext(base: Context, private val openInApp: (String) -> Boolean) : ContextWrapper(base) {
    private fun isShown(intent: Intent?): Boolean {
        val url = intent?.takeIf { it.action == Intent.ACTION_VIEW && it.component == null && it.type == null }?.dataString ?: return false
        return url.startsWith("http", ignoreCase = true) && openInApp(url)
    }

    override fun startActivity(intent: Intent?) {
        if (!isShown(intent)) super.startActivity(intent)
    }

    override fun startActivity(intent: Intent?, options: Bundle?) {
        if (!isShown(intent)) super.startActivity(intent, options)
    }
}

@Composable
internal fun RouteWebLinks(openInApp: (String) -> Boolean, content: @Composable () -> Unit) {
    val context = LocalContext.current
    val open = rememberUpdatedState(openInApp)
    val routed = remember(context) { LinkRoutingContext(context) { url -> open.value(url) } }
    CompositionLocalProvider(LocalContext provides routed, content = content)
}

/** Markdown an agent wrote about work on [environmentId], outside a chat. Its pull requests, issues and threads open in the app. */
@Composable
internal fun RoutedMarkdown(markdown: String, environmentId: String?, modifier: Modifier = Modifier, threadId: String? = null) {
    val navigator = LocalGoatNavigator.current
    val links = LocalBotLinks.current
    val outer = LocalRichContentScope.current
    val client = LocalMarkdownClient.current ?: outer?.host as? GoatCoreClient
    val document: @Composable () -> Unit = {
        RouteWebLinks(
            openInApp = open@{ url ->
                if (links != null) return@open links.openInApp(url)
                val runtime = client?.let(::resolveLiveThreadRuntime) ?: return@open false
                val route = forgeLinkRoute(url, environmentId, botRepositories(runtime, environmentId)) ?: return@open false
                navigator.canDraw(route) && navigator.push(route)
            },
        ) { RichMarkdownDocument(markdown = markdown, modifier = modifier) }
    }
    val host = client as? GoatRichContentHost
    if (outer != null || host == null || environmentId.isNullOrBlank()) return document()
    // Cards inside this text may show, but only the chat they belong to may act on them.
    val scope = remember(host, environmentId, threadId) { RichContentScope(host = host, environmentId = environmentId, threadId = threadId.orEmpty(), machineLabel = "", canOperateHost = false) }
    ProvideRichContent(scope, document)
}
