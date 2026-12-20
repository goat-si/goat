package si.goat.mobile.navigation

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
 * [trailingAction]); [subRow] is a row under the bar, such as RN's Threads search field (ThreadsTabHeader.tsx:91-116).
 */
@Composable
fun WorkspaceTabHeader(
    title: String,
    accountInitial: String,
    onOpenAccount: () -> Unit,
    trailingAction: (@Composable () -> Unit)? = null,
    subRow: (@Composable () -> Unit)? = null,
    modifier: Modifier = Modifier,
    titleSlot: (@Composable () -> Unit)? = null,
) {
    Column(modifier.zIndex(1f).fillMaxWidth().background(GoatTheme.colors.screen)) {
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
        subRow?.invoke()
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
