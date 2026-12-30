package si.goat.mobile.features.adaptive

import androidx.lifecycle.Lifecycle
import si.goat.mobile.navigation.GoatBackRouter
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.navigation.WorkspaceTab

internal class SplitBackRouter(
    navigator: GoatNavigator,
    lifecycle: Lifecycle,
    private val railMenuOpen: () -> Boolean,
    private val closeRailMenu: () -> Unit,
) : GoatBackRouter(navigator, lifecycle) {
    override val railDismissal get() = closeRailMenu.takeIf { railMenuOpen() }
    override val canReturnHome get() = fallbackTab() != null
    override val tracksProgress get() = navigator.stack.isNotEmpty()

    private fun fallbackTab(): WorkspaceTab? = androidFallbackBackTab(WorkspaceTab.FIXED_ORDER, navigator.selectedTab)

    override fun handleWorkspaceBack(gestured: Boolean) {
        val stack = navigator.stack
        val top = stack.lastOrNull()
        when {
            top != null && top.route.presentation is GoatRoutePresentation.FormSheet -> {
                // Run the guard at dispatch time, even if a layout transition remounts the sheet.
                if (!navigator.removalBlocked(top.key)) sheetDismissRequests += 1
            }
            top != null -> {
                val count = splitBackPopCount(stack)
                // Check the whole pop before changing the stack, including repeated thread entries.
                if (stack.takeLast(count).asReversed().none { navigator.removalBlocked(it.key) }) {
                    repeat(count) { navigator.goBack() }
                }
            }
            else -> fallbackTab()?.let { navigator.selectTab(it) }
        }
    }
}
