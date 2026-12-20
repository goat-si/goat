package si.goat.mobile.features.adaptive

import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab

/**
 * RN projectStackPresentation as WorkspaceStackView uses it (features/layout/createWorkspaceStackNavigator.android.tsx:
 * 33-49): in a split, every card route up to the first sheet or modal stays in the detail column beside the
 * rail and the list; that first overlay and everything above it are drawn over the whole window.
 */
data class SplitStackProjection(
    val detail: List<GoatStackEntry>,
    val overlays: List<GoatStackEntry>,
)

fun projectSplitStack(stack: List<GoatStackEntry>): SplitStackProjection {
    val first = stack.indexOfFirst { it.route.presentation !is GoatRoutePresentation.Card }
    return if (first < 0) SplitStackProjection(stack, emptyList()) else SplitStackProjection(stack.take(first), stack.drop(first))
}

/**
 * How many entries Back removes from the top of the stack in a split (lib/android-workspace-navigation.ts:4-12, 55-63):
 * one, or for a Thread every copy of that same thread stacked under it (Git confirmations push copies), so Back
 * lands on what was open before the thread. 0 at Home.
 */
fun splitBackPopCount(stack: List<GoatStackEntry>): Int {
    if (stack.isEmpty()) return 0
    var index = stack.lastIndex
    val ref = (stack[index].route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Existing
    if (ref != null) {
        while (index > 0 && ((stack[index - 1].route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Existing)?.ref == ref.ref) {
            index -= 1
        }
    }
    return stack.size - index
}

/** RN androidFallbackBackTab (features/workspace/workspace-tabs-state.ts): Back at Home on another tab returns to Bots. */
fun androidFallbackBackTab(enabled: List<WorkspaceTab>, current: WorkspaceTab): WorkspaceTab? {
    val fallback = if (WorkspaceTab.BOTS in enabled) WorkspaceTab.BOTS else enabled.firstOrNull()
    return fallback?.takeIf { it != current }
}

/**
 * The page that fills the area beside the rail without a list: Inbox and Library, and Settings while one of its
 * routes is the topmost workspace route (AdaptiveWorkspaceLayout.tsx:181-183, android-workspace-tabs.ts:30-37).
 */
fun isWorkspacePage(navigator: GoatNavigator): Boolean =
    navigator.isSettingsOpen || navigator.selectedTab == WorkspaceTab.INBOX || navigator.selectedTab == WorkspaceTab.LIBRARY

/**
 * RN isPrimarySidebarPinned with nativeWorkspace false (lib/layout.ts:248-263): Home or the Settings list with
 * nothing above it, where the list cannot be hidden.
 */
fun isListPinned(detail: List<GoatStackEntry>): Boolean =
    detail.isEmpty() || (detail.size == 1 && detail.single().route.name == GoatRouteName.Settings)

/**
 * The rail's tab selection (AndroidWorkspaceNavigation.android.tsx:173-186, android-workspace-tabs.ts:22-28): the
 * root stack resets to Home alone, or to the Settings list over Home, whatever was open (sheets included).
 */
fun GoatNavigator.resetToRailDestination(destination: RailDestination) {
    when (destination) {
        is RailDestination.Tab -> {
            popToWorkspace()
            selectTab(destination.tab)
        }
        RailDestination.Settings -> {
            popToWorkspace()
            selectSettingsTab()
        }
    }
}

/** A destination on the rail: one of the four tabs, or Settings pinned at the bottom. */
sealed interface RailDestination {
    data class Tab(val tab: WorkspaceTab) : RailDestination
    data object Settings : RailDestination
}

/** RN selectedNavigationTab on the rail: Settings while it is open, else the selected tab. */
fun selectedRailDestination(navigator: GoatNavigator): RailDestination =
    if (navigator.isSettingsOpen) RailDestination.Settings else RailDestination.Tab(navigator.selectedTab)
