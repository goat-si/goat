package si.goat.mobile.navigation

import si.goat.mobile.designsystem.theme.GoatLayout
import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.Box
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.zIndex
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatAccountAvatarButton
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderTitle
import si.goat.mobile.designsystem.components.GoatTabHeader
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * The one top bar of Bots, Threads, Inbox and Library (RN WorkspaceTabHeader.tsx:21-91), drawn by lane A4's
 * shared [GoatTabHeader] (the iOS header's shape, no divider: pass-2 U1-24). The account avatar leads and opens
 * the account menu, spoken "Account menu" (AccountMenuPopover.tsx:36); the tab's title is centered and one
 * trailing button follows. The title and the trailing button belong to each tab (lane A2: [titleSlot],
 * [trailingAction]); [search] takes the place of the bar at its height, so the list below stays where it is.
 */
@Composable
fun WorkspaceTabHeader(
    title: String,
    accountInitial: String,
    onOpenAccount: () -> Unit,
    trailingAction: (@Composable () -> Unit)? = null,
    search: (@Composable () -> Unit)? = null,
    modifier: Modifier = Modifier,
    titleSlot: (@Composable () -> Unit)? = null,
) {
    Column(modifier.zIndex(1f).fillMaxWidth().background(GoatTheme.colors.screen)) {
        if (search != null) {
            Box(
                Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.statusBars).height(GoatLayout.HeaderHeight),
                contentAlignment = Alignment.CenterStart,
            ) { search() }
        } else {
            GoatTabHeader(
                leading = {
                    // RN shows one initial (AccountMenuPopover.tsx:25-56).
                    GoatAccountAvatarButton(
                        initials = accountInitial.trim().take(1).ifEmpty { "G" },
                        contentDescription = stringResource(R.string.account_menu),
                        onClick = onOpenAccount,
                    )
                },
                trailing = trailingAction,
                center = { titleSlot?.invoke() ?: GoatHeaderTitle(title) },
            )
        }
    }
}

/** A header trailing button with a drawable: lane A4's shared circle button. */
@Composable
fun WorkspaceHeaderIconButton(
    @DrawableRes iconRes: Int,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    GoatHeaderCircleButton(iconRes = iconRes, contentDescription = contentDescription, onClick = onClick, modifier = modifier)
}

/** A header trailing button with a vector icon: lane A4's shared circle button. */
@Composable
fun WorkspaceHeaderIconButton(
    imageVector: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    GoatHeaderCircleButton(icon = imageVector, contentDescription = contentDescription, onClick = onClick, modifier = modifier)
}
