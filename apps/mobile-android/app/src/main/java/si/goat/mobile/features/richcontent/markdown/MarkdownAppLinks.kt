package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.core.models.CodexThreadLink
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.GoatNavigator

/**
 * Whether [GoatNavigator.open] would open [link] here: the same routes it needs drawable, checked without
 * opening anything. Markdown shows an app link as a link only when this is true (audit N7-401); a link to a
 * screen this build does not have stays plain text instead of a tap that does nothing.
 */
fun GoatNavigator.canOpenLink(link: GoatDeepLink): Boolean = when (link) {
    is GoatDeepLink.Tab -> true
    GoatDeepLink.SettingsTab -> canDraw(GoatRoute.Settings)
    is GoatDeepLink.SettingsPage -> canDraw(GoatRoute.Settings) && canDraw(link.page)
    is GoatDeepLink.Detail -> canDraw(link.route)
    is GoatDeepLink.Draft -> canDraw(GoatRoute.Thread(GoatThreadTarget.Draft(link.draft))) && link.then?.let(::canDraw) != false
    is GoatDeepLink.Route -> canDraw(link.route)
}

/** Pages that connect another computer or carry out something. An agent, or a page it quotes, can write any link into a message. */
private val NEVER_FROM_A_MESSAGE = setOf(
    GoatRouteName.Pair, GoatRouteName.ConnectionsNew, GoatRouteName.SettingsEnvironmentNew, GoatRouteName.GitConfirm, GoatRouteName.Decisions,
)

/**
 * The app link of a message, or null for one that must not open from there. [GoatDeepLink.parse] serves links from outside the
 * app as well, such as the pairing code a person scans, so it accepts more than a message may. It refuses approvals and sign-in
 * callbacks everywhere.
 */
internal fun messageAppLink(href: String): GoatDeepLink? =
    parseArtifactLinkHref(href)?.let { GoatDeepLink.Route(it.route(it.host.orEmpty())) }
        ?: GoatDeepLink.parse(href)?.takeUnless { it.isNeverFromAMessage() }

/**
 * Whether [url] is a web address that Android hands back to this app, where it would open one of those pages. The app reads such an
 * address with the same function when it arrives. An `http` address counts too, because the site sends it on to `https`. What the core
 * refuses on GOAT's own sites stays here too, since a browser may read it more freely. A page that only the site has opens there.
 */
internal fun isWebLinkNeverFromAMessage(url: String): Boolean {
    val address = url.trim()
    val https = if (address.startsWith("http://", ignoreCase = true)) "https://" + address.substring("http://".length) else address
    val authority = https.substringAfter("://", "").takeWhile { it !in "/\\?#" }
    val host = authority.substringAfterLast('@').substringBefore(':').trimEnd('.').lowercase()
    val isHome = https.substringAfter("://", "").substring(authority.length).substringBefore('#').trimStart('/', '\\').let { it.isEmpty() || it.startsWith('?') }
    return when (host) {
        in GoatDeepLink.pairingSites -> !isHome || '?' in https
        in GoatDeepLink.ownSites -> !GoatDeepLink.isReadable ||
            !isHome && (GoatDeepLink.isRefused(https) || GoatDeepLink.parseHttpsAppLink(https)?.isNeverFromAMessage() == true)
        else -> false
    }
}

private fun GoatDeepLink.isNeverFromAMessage(): Boolean {
    val route = when (this) {
        is GoatDeepLink.Route -> route
        is GoatDeepLink.Detail -> route
        is GoatDeepLink.SettingsPage -> page
        is GoatDeepLink.Draft -> then
        is GoatDeepLink.Tab, GoatDeepLink.SettingsTab -> null
    }
    return route?.name in NEVER_FROM_A_MESSAGE
}

private val THREAD_LINK_PREFIXES = listOf("goat-thread://v1/", "t3-thread://v1/")

/**
 * RN `parseThreadLinkHref` (packages/shared/src/threadLinks.ts:155): the thread id of a `goat-thread://v1/<id>` or
 * legacy `t3-thread://v1/<id>` link, as written (ids can hold percent escapes of their own), or the one a Codex link names, or null.
 */
fun parseThreadLinkHref(href: String): String? {
    val prefix = THREAD_LINK_PREFIXES.firstOrNull { href.startsWith(it) } ?: return CodexThreadLink.threadIdOf(href)
    return href.substring(prefix.length).takeIf { id -> id.isNotEmpty() && id.none { it.isWhitespace() || it.isISOControl() } }
}

/** The thread a thread link opens: the id in the environment of the message that holds the link (threadLinks.ts:10-12). */
fun threadLinkRoute(threadId: String, environmentId: String): GoatRoute.Thread =
    GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId)))

/** A thread link is a link only with an environment to resolve it in and a Thread screen to show it (audit N9-101). */
fun GoatNavigator.canOpenThreadLink(threadId: String, environmentId: String?): Boolean =
    !environmentId.isNullOrBlank() && canDraw(threadLinkRoute(threadId, environmentId))
