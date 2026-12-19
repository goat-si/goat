package si.goat.mobile.features.pullrequests.ui

import androidx.compose.foundation.layout.PaddingValues
import si.goat.mobile.ui.components.GoatCard
import si.goat.mobile.ui.components.GoatHeaderCircleButton
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared chrome for the pull request routes. Shapes follow the native iOS trunk (header circle buttons, rounded
 * cards, pills); behavior follows RN's Android headers (AndroidScreenHeader, AndroidSheetHeader,
 * AndroidAnchoredMenu in apps/mobile/src/components/ui).
 */

/**
 * Bottom room every pull request tab list leaves so its last row clears the floating action toolbar
 * (RN PullRequestRouteScreen.tsx:692, 780-785: toolbar height plus 24).
 */
val PullRequestToolbarClearance = 104.dp

/** One row of an anchored overflow menu (RN AndroidAnchoredMenu / Toolbar.Menu items). */
data class PullRequestMenuItem(
    val id: String,
    val title: String,
    val subtitle: String? = null,
    val enabled: Boolean = true,
    val destructive: Boolean = false,
    val checked: Boolean? = null,
)

/** Card header: back circle, title and optional subtitle, trailing actions (RN AndroidScreenHeader). */
@Composable
fun PullRequestCardHeader(
    title: String,
    onBack: (() -> Unit)?,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    actions: @Composable RowScope.() -> Unit = {},
) {
    Column(
        modifier
            .fillMaxWidth()
            .background(GoatTheme.colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars),
    ) {
        HeaderRow(title, subtitle, onBack, Icons.AutoMirrored.Rounded.ArrowBack, "Back", actions)
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
    }
}

/** Sheet header: close or back circle, title, trailing actions (RN AndroidSheetHeader). No status bar inset. */
@Composable
fun PullRequestSheetHeader(
    title: String,
    onClose: (() -> Unit)?,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    closeIsBack: Boolean = false,
    actions: @Composable RowScope.() -> Unit = {},
) {
    Column(modifier.fillMaxWidth()) {
        HeaderRow(
            title = title,
            subtitle = subtitle,
            onLeading = onClose,
            leadingIcon = if (closeIsBack) Icons.AutoMirrored.Rounded.ArrowBack else Icons.Rounded.Close,
            leadingLabel = if (closeIsBack) "Back" else "Close",
            actions = actions,
        )
    }
}

@Composable
private fun HeaderRow(
    title: String,
    subtitle: String?,
    onLeading: (() -> Unit)?,
    leadingIcon: ImageVector,
    leadingLabel: String,
    actions: @Composable RowScope.() -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(GoatTokens.HeaderRowHeight + if (subtitle != null) 8.dp else 0.dp)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(GoatTokens.HeaderActionGap),
    ) {
        if (onLeading != null) {
            PullRequestCircleButton(icon = leadingIcon, contentDescription = leadingLabel, onClick = onLeading)
        } else {
            Spacer(Modifier.size(8.dp))
        }
        Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = GoatTheme.colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = GoatTheme.colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        actions()
    }
}

/** Lane A4's header circle button (iOS shape) inside a 48dp touch target. */
@Composable
fun PullRequestCircleButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    GoatHeaderCircleButton(
        icon = icon,
        contentDescription = contentDescription,
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
    )
}

/** A circle button that opens an anchored menu. Hidden when [items] is empty (no control that does nothing). */
@Composable
fun PullRequestMenuButton(
    contentDescription: String,
    items: List<PullRequestMenuItem>,
    onSelect: (PullRequestMenuItem) -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector = Icons.Rounded.MoreVert,
) {
    if (items.isEmpty()) return
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        PullRequestCircleButton(icon = icon, contentDescription = contentDescription, onClick = { open = true })
        PullRequestMenu(expanded = open, items = items, onDismiss = { open = false }, onSelect = {
            open = false
            onSelect(it)
        })
    }
}

/** The anchored menu itself, for callers that anchor it to their own control. */
@Composable
fun PullRequestMenu(
    expanded: Boolean,
    items: List<PullRequestMenuItem>,
    onDismiss: () -> Unit,
    onSelect: (PullRequestMenuItem) -> Unit,
) {
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        containerColor = GoatTheme.colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
    ) {
        items.forEach { item ->
            DropdownMenuItem(
                enabled = item.enabled,
                onClick = { onSelect(item) },
                text = {
                    Column {
                        Text(
                            item.title,
                            style = MaterialTheme.typography.bodyLarge,
                            color = if (item.destructive) GoatTheme.colors.danger else GoatTheme.colors.foreground,
                        )
                        if (item.subtitle != null) {
                            Text(item.subtitle, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
                        }
                    }
                },
                trailingIcon = if (item.checked == true) {
                    { Icon(Icons.Rounded.Check, contentDescription = "Selected", tint = GoatTheme.colors.foreground) }
                } else {
                    null
                },
            )
        }
    }
}

/** RN EmptyState (components/ui/EmptyState.tsx): centered title, detail and an optional action. */
@Composable
fun PullRequestEmptyState(
    title: String,
    detail: String?,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    Column(
        modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            title,
            style = MaterialTheme.typography.titleMedium,
            color = GoatTheme.colors.foreground,
            textAlign = TextAlign.Center,
            modifier = Modifier.semantics { heading() },
        )
        if (detail != null) {
            Text(
                detail,
                style = MaterialTheme.typography.bodyMedium,
                color = GoatTheme.colors.foregroundMuted,
                textAlign = TextAlign.Center,
                modifier = Modifier.widthIn(max = 320.dp),
            )
        }
        if (actionLabel != null && onAction != null) {
            TextButton(onClick = onAction) {
                Text(actionLabel, style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
            }
        }
    }
}

/** A rounded card group (RN PullRequestCardGroup) on lane A4's GoatCard. */
@Composable
fun PullRequestCardGroup(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    GoatCard(modifier = modifier.fillMaxWidth(), contentPadding = PaddingValues(0.dp), content = content)
}

/** Open, Draft, Merged or Closed pill with the PR state tokens. */
@Composable
fun PullRequestStatePill(state: PullRequestState, isDraft: Boolean, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val (label, fg, bg) = when {
        state == PullRequestState.MERGED -> Triple("Merged", colors.prMerged, colors.prMergedSurface)
        state == PullRequestState.CLOSED -> Triple("Closed", colors.prClosed, colors.prClosedSurface)
        isDraft -> Triple("Draft", colors.prDraft, colors.prDraftSurface)
        else -> Triple("Open", colors.prOpen, colors.prOpenSurface)
    }
    Text(
        label,
        style = MaterialTheme.typography.labelMedium,
        color = fg,
        modifier = modifier
            .clip(RoundedCornerShape(50))
            .background(bg)
            .padding(horizontal = 8.dp, vertical = 2.dp),
    )
}
