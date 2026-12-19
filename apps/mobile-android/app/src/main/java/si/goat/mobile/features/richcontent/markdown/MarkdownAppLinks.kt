package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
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
