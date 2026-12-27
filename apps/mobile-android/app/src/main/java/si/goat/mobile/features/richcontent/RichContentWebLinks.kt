package si.goat.mobile.features.richcontent

import androidx.compose.ui.platform.LocalContext
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.runtime.Composable
import androidx.compose.runtime.currentComposer
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import kotlinx.coroutines.CoroutineScope
import si.goat.mobile.R
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.richcontent.markdown.ThreadLinkTarget
import si.goat.mobile.features.richcontent.markdown.ForgeLinks
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage
import si.goat.mobile.features.richcontent.markdown.openInAppMarkdownLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Where an address on the computer's own `localhost` can be opened from this phone. */
internal sealed interface LoopbackTarget {
    data class Reachable(val url: String) : LoopbackTarget
    /** The computer is reached through a relay, which carries no web pages. */
    data class OnlyThere(val address: String, val computer: String) : LoopbackTarget
}

internal object RichContentWebLinks {
    private val WEB = Regex("""^https?://""", RegexOption.IGNORE_CASE)
    private val LOOPBACK = Regex("""^(https?://)(localhost|127(?:\.\d{1,3}){3}|0\.0\.0\.0|\[::1])((?::\d{1,5})?)(?=[/?#]|$)""", RegexOption.IGNORE_CASE)
    private val ENDPOINT = Regex("""^(?:[a-z]+://)?(\[[0-9a-fA-F:]+]|[A-Za-z0-9.-]+)(?::\d+)?(?:/.*)?$""")

    fun isWeb(url: String): Boolean = WEB.containsMatchIn(url)

    /** True when the app itself showed [url], said why it cannot, or refuses it. False leaves it to the browser. */
    fun open(context: Context, navigator: GoatNavigator?, scope: RichContentScope, url: String): Boolean {
        if (!isWeb(url)) return false
        if (isWebLinkNeverFromAMessage(url)) return true
        if (navigator != null && ForgeLinks.open(navigator, scope, url)) return true
        return when (val target = loopback(scope, url)) {
            null -> false
            is LoopbackTarget.Reachable -> openBrowser(context, target.url)
            is LoopbackTarget.OnlyThere -> {
                Toast.makeText(context, context.getString(R.string.b25_localhost_elsewhere, target.address, target.computer), Toast.LENGTH_LONG).show()
                true
            }
        }
    }

    /** `localhost` in a message is the computer the agent works on, never this phone (RN `openEnvironmentUrl.ts`). */
    fun loopback(scope: RichContentScope, url: String): LoopbackTarget? {
        val match = LOOPBACK.find(url) ?: return null
        val client = scope.host as? GoatCoreClient ?: return null
        val host = client.workspace.value.hosts.firstOrNull { it.id == scope.environmentId } ?: return null
        val (scheme, name, port) = match.destructured
        val address = directAddress(host) ?: return LoopbackTarget.OnlyThere(name + port, host.name)
        return LoopbackTarget.Reachable(scheme + address + url.substring(scheme.length + name.length))
    }

    private fun directAddress(host: HostConnectionSummary): String? {
        val address = ENDPOINT.matchEntire(host.endpointSummary.trim())?.groupValues?.get(1)?.takeIf { '.' in it || ':' in it } ?: return null
        return when (host.routeKind) {
            ConnectionRouteKind.DIRECT_LAN -> address
            // The first address known may be one of the home network, which is out of reach from here.
            ConnectionRouteKind.TAILSCALE -> address.takeIf { it.startsWith("100.") || it.endsWith(".ts.net") }
            else -> null
        }
    }

    /** Whether [url], which an agent or anyone on a forge may have written, can leave the app: a web page that Android does not hand back to pairing. */
    fun mayLeave(url: String): Boolean = isWeb(url) && !isWebLinkNeverFromAMessage(url)

    fun openBrowser(context: Context, url: String): Boolean = mayLeave(url) &&
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(forSystem(url))).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess

    /** Android finds no app for `Https://`: it compares the scheme letter for letter. */
    fun forSystem(url: String): String = Uri.parse(url).normalizeScheme().toString()

    /** Opens [url] in the browser, or says that it did not open. */
    fun openBrowserOrSay(context: Context, url: String) {
        if (!openBrowser(context, url)) sayNotOpened(context)
    }

    /** The same through the [browser] of the screen. */
    fun openBrowserOrSay(context: Context, browser: UriHandler, url: String) {
        if (!mayLeave(url) || runCatching { browser.openUri(forSystem(url)) }.isFailure) sayNotOpened(context)
    }

    fun sayNotOpened(context: Context) = Toast.makeText(context, R.string.b25_link_failed, Toast.LENGTH_LONG).show()
}

/** The navigator around this content, asked for only when a link is tapped. Null in content that is drawn without one. */
@Composable
internal fun rememberNavigatorLookup(): () -> GoatNavigator? {
    val locals = currentComposer.currentCompositionLocalMap
    return remember(locals) { { runCatching { locals[LocalGoatNavigator] }.getOrNull() } }
}

/**
 * Opens the links of a message: pull requests, issues, threads and files in the app, everything else in the browser. It
 * works in a thread and in a bot chat alike, because it only reads the [RichContentScope] around it.
 */
@Composable
internal fun rememberMessageLinkHandler(): UriHandler {
    val browser = LocalUriHandler.current
    val scope = LocalRichContentScope.current
    val navigator = rememberNavigatorLookup()
    val lookups = rememberCoroutineScope()
    val context = LocalContext.current
    return remember(browser, scope, navigator, lookups, context) {
        MessageLinkHandler(
            browser, scope, navigator, lookups,
            onThreadUnavailable = { target ->
                val text = if (target == ThreadLinkTarget.Ambiguous) R.string.rich_thread_link_ambiguous else R.string.rich_thread_link_unplaced
                Toast.makeText(context, context.getString(text), Toast.LENGTH_LONG).show()
            },
            onNotOpened = { RichContentWebLinks.sayNotOpened(context) },
        )
    }
}

internal class MessageLinkHandler(
    private val browser: UriHandler,
    private val scope: RichContentScope?,
    private val navigator: () -> GoatNavigator?,
    private val lookups: CoroutineScope,
    private val onThreadUnavailable: (ThreadLinkTarget) -> Unit = {},
    private val onNotOpened: () -> Unit = {},
) : UriHandler {
    override fun openUri(uri: String) {
        if (isWebLinkNeverFromAMessage(uri)) return
        if (RichContentWebLinks.isWeb(uri)) {
            if (scope?.onOpenWebLink?.invoke(uri) != true) openOutside(uri)
            return
        }
        val opened = navigator()?.let { openInAppMarkdownLink(it, scope, uri, lookups = lookups, onThreadUnavailable = onThreadUnavailable) } == true
        if (!opened && uri.startsWith("mailto:", ignoreCase = true)) openOutside(uri)
    }

    /** The system's handler throws when no app takes the address, such as a mail link on a phone without a mail app. */
    private fun openOutside(uri: String) {
        runCatching { browser.openUri(RichContentWebLinks.forSystem(uri)) }.onFailure { onNotOpened() }
    }
}
