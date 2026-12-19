package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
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

private val THREAD_LINK_PREFIXES = listOf("goat-thread://v1/", "t3-thread://v1/")

/**
 * RN `parseThreadLinkHref` (packages/shared/src/threadLinks.ts:155): the thread id of a `goat-thread://v1/<id>` or
 * legacy `t3-thread://v1/<id>` link, as written (ids can hold percent escapes of their own), or null.
 */
fun parseThreadLinkHref(href: String): String? {
    val prefix = THREAD_LINK_PREFIXES.firstOrNull { href.startsWith(it) } ?: return null
    return href.substring(prefix.length).takeIf { id -> id.isNotEmpty() && id.none { it.isWhitespace() } }
}

/** The thread a thread link opens: the id in the environment of the message that holds the link (threadLinks.ts:10-12). */
fun threadLinkRoute(threadId: String, environmentId: String): GoatRoute.Thread =
    GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId)))

/** A thread link is a link only with an environment to resolve it in and a Thread screen to show it (audit N9-101). */
fun GoatNavigator.canOpenThreadLink(threadId: String, environmentId: String?): Boolean =
    !environmentId.isNullOrBlank() && canDraw(threadLinkRoute(threadId, environmentId))
