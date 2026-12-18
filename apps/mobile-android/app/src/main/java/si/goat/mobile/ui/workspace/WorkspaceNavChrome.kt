package si.goat.mobile.ui.workspace

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.FloatingActionButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun WorkspaceBottomNavBar(
    selectedTab: WorkspaceTab,
    needsYouCount: Int,
    onSelectTab: (WorkspaceTab) -> Unit,
) {
    val colors = GoatTheme.colors
    NavigationBar(
        containerColor = colors.navSurface,
        tonalElevation = 0.dp,
    ) {
        WorkspaceTab.FIXED_ORDER.forEach { tab ->
            val selected = tab == selectedTab
            val showBadge = tab.showsAttentionBadge(needsYouCount)
            NavigationBarItem(
                selected = selected,
                onClick = { onSelectTab(tab) },
                icon = {
                    TabIconWithAttentionBadge(
                        iconRes = tab.iconRes,
                        showBadge = showBadge,
                        badgeCount = needsYouCount,
                    )
                },
                label = {
                    Text(
                        text = stringResource(tab.labelRes),
                        style = MaterialTheme.typography.labelMedium,
                    )
                },
                colors = NavigationBarItemDefaults.colors(
                    selectedIconColor = colors.foreground,
                    selectedTextColor = colors.foreground,
                    unselectedIconColor = colors.foregroundMuted,
                    unselectedTextColor = colors.foregroundMuted,
                    indicatorColor = colors.navSelectedIndicator,
                ),
            )
        }
    }
}

@Composable
internal fun WorkspaceSideRail(
    usesWideRail: Boolean,
    selectedTab: WorkspaceTab,
    needsYouCount: Int,
    onSelectTab: (WorkspaceTab) -> Unit,
    onCreateNewThread: () -> Unit,
) {
    val colors = GoatTheme.colors
    val railWidth = if (usesWideRail) 96.dp else 80.dp

    NavigationRail(
        modifier = Modifier
            .width(railWidth)
            .fillMaxHeight(),
        containerColor = colors.navSurface,
        header = {
            Spacer(modifier = Modifier.height(12.dp))
            NewThreadFab(onClick = onCreateNewThread)
            Spacer(modifier = Modifier.height(12.dp))
        },
    ) {
        WorkspaceTab.FIXED_ORDER.forEach { tab ->
            val selected = tab == selectedTab
            val showBadge = tab.showsAttentionBadge(needsYouCount)
            NavigationRailItem(
                selected = selected,
                onClick = { onSelectTab(tab) },
                icon = {
                    TabIconWithAttentionBadge(
                        iconRes = tab.iconRes,
                        showBadge = showBadge,
                        badgeCount = needsYouCount,
                    )
                },
                label = {
                    Text(
                        text = stringResource(tab.labelRes),
                        style = MaterialTheme.typography.labelMedium,
                    )
                },
                colors = NavigationRailItemDefaults.colors(
                    selectedIconColor = colors.foreground,
                    selectedTextColor = colors.foreground,
                    unselectedIconColor = colors.foregroundMuted,
                    unselectedTextColor = colors.foregroundMuted,
                    indicatorColor = colors.navSelectedIndicator,
                ),
            )
        }
    }
}

@Composable
internal fun NewThreadFab(onClick: () -> Unit) {
    val colors = GoatTheme.colors
    FloatingActionButton(
        onClick = onClick,
        containerColor = colors.primary,
        contentColor = colors.onPrimary,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        elevation = FloatingActionButtonDefaults.elevation(
            defaultElevation = 0.dp,
            pressedElevation = 0.dp,
        ),
    ) {
        Icon(
            painter = painterResource(R.drawable.ic_goat_new_thread),
            contentDescription = stringResource(R.string.action_new_thread),
            modifier = Modifier.size(22.dp),
        )
    }
}

@Composable
internal fun TabIconWithAttentionBadge(
    iconRes: Int,
    showBadge: Boolean,
    badgeCount: Int,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier.size(28.dp),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painter = painterResource(iconRes),
            contentDescription = null,
            modifier = Modifier.size(22.dp),
        )
        if (showBadge) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .size(10.dp)
                    .clip(CircleShape)
                    .background(colors.attention)
                    .border(1.5.dp, colors.navSurface, CircleShape)
                    .semantics {
                        contentDescription = "$badgeCount items need your attention"
                    },
            )
        }
    }
}

@Composable
internal fun SplitDetailEmptyPane(
    onStartThread: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = "Select a thread",
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
        )
        Spacer(modifier = Modifier.height(8.dp))
        Text(
            text = "Choose a conversation from the sidebar or start a new thread to stream live output.",
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
        )
        Spacer(modifier = Modifier.height(20.dp))
        Button(
            onClick = onStartThread,
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.primary,
                contentColor = colors.onPrimary,
            ),
            modifier = Modifier.height(GoatTokens.MinTouchTarget),
        ) {
            Text(text = stringResource(R.string.action_new_thread))
        }
    }
}
