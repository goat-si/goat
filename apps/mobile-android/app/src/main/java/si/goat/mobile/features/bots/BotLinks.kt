package si.goat.mobile.features.bots

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.R
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.richcontent.markdown.ThreadLinkTarget
import si.goat.mobile.features.richcontent.markdown.canOpenThreadLink
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage
import si.goat.mobile.features.richcontent.markdown.openInAppMarkdownLink
import si.goat.mobile.features.richcontent.markdown.parseArtifactLinkHref
import si.goat.mobile.features.richcontent.markdown.parseThreadLinkHref
import si.goat.mobile.features.richcontent.markdown.route
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Opens the links of a bot chat: a thread, pull request or issue in the app, everything else in the browser. */
internal class BotLinkOpener(
    private val navigator: GoatNavigator,
    private val context: Context,
    private val scope: RichContentScope?,
    private val onFailed: (String) -> Unit,
) {
    fun canOpen(href: String): Boolean {
        parseArtifactLinkHref(href)?.let { return navigator.canDraw(it.route(it.host ?: scope?.environmentId ?: return false)) }
        val threadId = parseThreadLinkHref(href) ?: return isWeb(href)
        return scope != null && navigator.canOpenThreadLink(threadId, scope.environmentId)
    }

    fun open(href: String) {
        if (!isWeb(href)) {
            openInAppMarkdownLink(navigator, scope, href) { target ->
                onFailed(context.getString(if (target == ThreadLinkTarget.Ambiguous) R.string.rich_thread_link_ambiguous else R.string.rich_thread_link_unplaced))
            }
            return
        }
        // The same way as a link in a reply, so a pull request opens in the app and pairing does not open at all.
        if (scope?.onOpenWebLink?.invoke(href) == true || isWebLinkNeverFromAMessage(href)) return
        if (!RichContentWebLinks.openBrowser(context, href)) onFailed(context.getString(R.string.b25_link_failed))
    }

    private fun isWeb(href: String) = RichContentWebLinks.isWeb(href)
}

internal val LocalBotLinks = staticCompositionLocalOf<BotLinkOpener?> { null }

@Composable
internal fun ProvideBotLinks(viewModel: GoatBotFullViewModel, content: @Composable () -> Unit) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val scope = LocalRichContentScope.current
    val opener = remember(navigator, context, scope, viewModel) {
        BotLinkOpener(navigator, context, scope, viewModel::showActionError)
    }
    CompositionLocalProvider(LocalBotLinks provides opener, content = content)
}
