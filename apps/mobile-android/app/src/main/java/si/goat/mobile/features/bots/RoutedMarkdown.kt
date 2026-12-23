package si.goat.mobile.features.bots

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument

/** The client whose computers know the repositories, for Markdown outside a bot chat. */
internal val LocalMarkdownClient = staticCompositionLocalOf<GoatCoreClient?> { null }

/**
 * Markdown an agent wrote about work on [environmentId]. Its pull requests, issues and threads open in the app, through the
 * [RichContentScope.onOpenWebLink] of the chat around it. Outside a chat it gets a scope of its own, which has the same hook.
 */
@Composable
internal fun RoutedMarkdown(markdown: String, environmentId: String?, modifier: Modifier = Modifier, threadId: String? = null) {
    val outer = LocalRichContentScope.current
    val host = LocalMarkdownClient.current as? GoatRichContentHost
    if (outer != null || host == null || environmentId.isNullOrBlank()) return RichMarkdownDocument(markdown = markdown, modifier = modifier)
    // Cards inside this text may show, but only the chat they belong to may act on them.
    val scope = remember(host, environmentId, threadId) { RichContentScope(host = host, environmentId = environmentId, threadId = threadId.orEmpty(), machineLabel = "", canOperateHost = false) }
    ProvideRichContent(scope) { RichMarkdownDocument(markdown = markdown, modifier = modifier) }
}
