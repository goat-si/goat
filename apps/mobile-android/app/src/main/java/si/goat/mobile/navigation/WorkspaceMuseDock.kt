package si.goat.mobile.navigation

import si.goat.mobile.designsystem.components.GoatDockField
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatCapsuleDock
import si.goat.mobile.designsystem.components.GoatDockComposer
import si.goat.mobile.designsystem.components.GoatDockItem
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * RN `WorkspaceMuseDock` (WorkspaceMuseDock.tsx:143-311), the phone's floating dock, drawn by lane A4's shared
 * [GoatCapsuleDock] (the iOS dock's shape). This file keeps RN's behavior: Bots and Threads show the composer
 * row with RN's copy (:147-152), the four tabs in RN order, the Inbox dot spoken with its waiting count
 * (:247-261), a re-tap of the selected tab does nothing (:176), and [selectedTab] is null while Settings is open
 * (no tab selected, :89-91). While the keyboard is up for [field] only the tabs
 * leave, and the caller hides the dock when it is up for another field (:143).
 */
@Composable
fun WorkspaceMuseDock(
    selectedTab: WorkspaceTab?,
    needsYouCount: Int,
    composer: DockComposer?,
    onComposer: () -> Unit,
    onSelectTab: (WorkspaceTab) -> Unit,
    modifier: Modifier = Modifier,
    keyboardUp: Boolean = false,
    field: GoatDockField? = null,
) {
    val composerLabel = composer?.let {
        stringResource(
            when (it) {
                DockComposer.MESSAGE_GOAT -> R.string.muse_message_goat
                DockComposer.NEW_THREAD -> R.string.action_new_thread
                DockComposer.NEW_TERMINAL -> R.string.muse_new_terminal
            },
        )
    }
    val items = WorkspaceTab.FIXED_ORDER.map { tab ->
        val label = stringResource(tab.labelRes)
        val showsDot = tab.showsAttentionBadge(needsYouCount)
        GoatDockItem(
            key = tab.name,
            label = label,
            icon = { tint -> Icon(painterResource(tab.iconRes), contentDescription = null, tint = tint, modifier = Modifier.size(20.dp)) },
            showsAttentionDot = showsDot,
            // RN speaks the Inbox tab with its waiting count (WorkspaceMuseDock.tsx:254-261).
            accessibilityLabel = if (showsDot) stringResource(R.string.muse_tab_waiting, label, needsYouCount) else label,
            // The dot itself is silent in RN; the label already says how many wait (pass-13 N14-309).
            attentionLabel = "",
        )
    }
    GoatCapsuleDock(
        items = if (keyboardUp) emptyList() else items,
        selectedKey = selectedTab?.name,
        onSelect = { item ->
            val tab = WorkspaceTab.valueOf(item.key)
            if (tab != selectedTab) onSelectTab(tab)
        },
        composer = composerLabel?.let { GoatDockComposer(placeholder = it, field = field, onClick = onComposer) },
        // Lane A4's GoatFloatingDockLayout places the dock: navigation bar, 14dp sides, 6dp below (pass-13 N14-302).
        // RN's dock is a solid card (WorkspaceMuseDock.tsx bg-card): the list must not show through the glass tint.
        modifier = modifier.fillMaxWidth().background(
            GoatTheme.colors.card,
            RoundedCornerShape(if (composerLabel == null) GoatRadius.Dock else GoatRadius.DockWithComposer),
        ),
    )
}
