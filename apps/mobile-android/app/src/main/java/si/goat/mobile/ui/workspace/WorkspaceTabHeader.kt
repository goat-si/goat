package si.goat.mobile.ui.workspace

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared 52dp top bar across Bots, Threads, Inbox, and Library tabs.
 *
 * Leading account button (`48dp` slot), centered title, and trailing action (`48dp` slot) keep
 * identical geometry on every tab so switching tabs never shifts chrome.
 */
@Composable
fun WorkspaceTabHeader(
    title: String,
    accountInitial: String,
    onOpenAccount: () -> Unit,
    trailingAction: (@Composable () -> Unit)? = null,
    subRow: (@Composable () -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val accountDescription = stringResource(R.string.action_open_account)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = GoatTokens.HeaderEdgePadding),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(GoatTokens.HeaderActionGap),
        ) {
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = accountDescription }
                    .clickable(role = Role.Button, onClick = onOpenAccount),
                contentAlignment = Alignment.CenterStart,
            ) {
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(CircleShape)
                        .background(colors.groupedCard)
                        .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = accountInitial.take(1).uppercase(),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            }

            Box(
                modifier = Modifier.weight(1f),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            }

            Box(
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
                contentAlignment = Alignment.CenterEnd,
            ) {
                if (trailingAction != null) {
                    trailingAction()
                } else {
                    Spacer(modifier = Modifier.size(GoatTokens.MinTouchTarget))
                }
            }
        }

        if (subRow != null) {
            subRow()
        }

        HorizontalDivider(
            thickness = GoatTokens.BorderWidth,
            color = colors.divider,
        )
    }
}

@Composable
fun WorkspaceHeaderIconButton(
    iconRes: Int,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .size(GoatTokens.MinTouchTarget)
            .semantics { this.contentDescription = contentDescription }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.CenterEnd,
    ) {
        Box(
            modifier = Modifier
                .size(38.dp)
                .clip(CircleShape)
                .background(colors.card)
                .border(GoatTokens.BorderWidth, colors.border, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                painter = painterResource(iconRes),
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}
