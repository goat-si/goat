package si.goat.mobile.ui.workspace

import androidx.compose.ui.unit.Dp
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Adaptive navigation posture driven by available window width:
 * - [COMPACT] (`< 600dp`): M3 bottom navigation bar + thumb-zone FAB.
 * - [MEDIUM] (`600dp..839dp`): M3 navigation rail + contextual sidebar/sheet.
 * - [EXPANDED] (`>= 840dp`): Wide navigation rail + persistent split-pane detail sidebar.
 */
enum class WorkspaceWindowLayout {
    COMPACT,
    MEDIUM,
    EXPANDED,
    ;

    val usesNavigationRail: Boolean
        get() = this != COMPACT

    val usesWideRail: Boolean
        get() = this == EXPANDED

    val showsSplitDetailPane: Boolean
        get() = this == EXPANDED

    companion object {
        fun fromWidth(width: Dp): WorkspaceWindowLayout = when {
            width >= GoatTokens.ExpandedBreakpoint -> EXPANDED
            width >= GoatTokens.MediumBreakpoint -> MEDIUM
            else -> COMPACT
        }
    }
}
