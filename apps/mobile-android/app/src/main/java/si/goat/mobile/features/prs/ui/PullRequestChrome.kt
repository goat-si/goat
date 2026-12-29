package si.goat.mobile.features.prs.ui

import si.goat.mobile.designsystem.l10n.CopyTranslator
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderMenuButton
import si.goat.mobile.designsystem.components.GoatHeaderTitle
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.components.GoatTabHeader
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingButton
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingKind
import si.goat.mobile.features.adaptive.rememberAdaptiveDetailLeadingKind
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Shared chrome for the pull request routes, drawn with lane A4's shared components: card headers on
 * [GoatTabHeader] (back circle, centred title, trailing circles; no divider, as on the iOS trunk), sheet headers on
 * [GoatSheetHeader], and every overflow, filter and agent menu on [GoatMenu] / [GoatHeaderMenuButton].
 * Behaviour follows RN's Android headers (AndroidScreenHeader, AndroidSheetHeader, AndroidAnchoredMenu).
 */

/**
 * Bottom room every pull request tab list leaves so its last row clears the floating action toolbar
 * (RN PullRequestRouteScreen.tsx:692, 780-785: toolbar height plus 24).
 */
val PullRequestToolbarClearance = 104.dp

/** One row of an overflow menu (RN AndroidAnchoredMenu / Toolbar.Menu items), drawn by [GoatMenu]. */
data class PullRequestMenuItem(
    val id: String,
    val title: String,
    val subtitle: String? = null,
    val enabled: Boolean = true,
    val destructive: Boolean = false,
    val checked: Boolean? = null,
)

/** The shared menu row for [item]; choosing it calls [onSelect] after the menu closes. */
fun PullRequestMenuItem.toGoatMenuAction(copy: (String) -> String = { it }, onSelect: (PullRequestMenuItem) -> Unit): GoatMenuAction = GoatMenuAction(
    id = id,
    title = copy(title),
    onClick = { onSelect(this) },
    subtitle = subtitle?.let(copy),
    enabled = enabled,
    selected = checked == true,
    destructive = destructive,
)

/** Card header: circular `<` back button, title (left-aligned or centered), trailing circles. */
@Composable
fun PullRequestCardHeader(
    title: String,
    onBack: (() -> Unit)?,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    titleAlignedStart: Boolean = false,
    allowSidebarToggle: Boolean = false,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val tr = appCopy()
    val hasLeading = rememberAdaptiveDetailLeadingKind(
        allowSidebarToggle = allowSidebarToggle,
        hasBack = onBack != null,
    ) != AdaptiveDetailLeadingKind.NONE
    if (titleAlignedStart) {
        val colors = GoatTheme.colors
        Box(
            modifier = modifier
                .fillMaxWidth()
                .background(colors.screen)
                .windowInsetsPadding(WindowInsets.statusBars),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(GoatLayout.HeaderHeight)
                    .padding(horizontal = 11.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                AdaptiveDetailLeadingButton(
                    onBack = onBack,
                    allowSidebarToggle = allowSidebarToggle,
                    backIcon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                )
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .padding(start = if (!hasLeading) 5.dp else 0.dp),
                ) {
                    Text(
                        text = tr.phrase(title),
                        style = MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.semantics { heading() },
                    )
                    if (subtitle != null) {
                        Text(
                            text = tr.phrase(subtitle),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically, content = actions)
            }
        }
        return
    }
    GoatTabHeader(
        modifier = modifier,
        leading = {
            AdaptiveDetailLeadingButton(
                onBack = onBack,
                allowSidebarToggle = allowSidebarToggle,
                backIcon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
            )
        },
        trailing = { Row(verticalAlignment = Alignment.CenterVertically, content = actions) },
        center = { PullRequestHeaderTitle(title, subtitle, Alignment.CenterHorizontally) },
    )
}

/**
 * Sheet header (lane A4's [GoatSheetHeader]): title, trailing controls and the close circle, with the optional
 * [subtitle] as a quiet line under the title. [closeIsBack] labels the close circle "Back" for sheets that RN
 * closes with a back control.
 */
@Composable
fun PullRequestSheetHeader(
    title: String,
    onClose: (() -> Unit)?,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    closeIsBack: Boolean = false,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val tr = appCopy()
    Column(modifier.fillMaxWidth()) {
        GoatSheetHeader(
            title = tr.phrase(title),
            onClose = onClose,
            closeContentDescription = stringResource(if (closeIsBack) R.string.action_back else R.string.action_close),
            trailing = { Row(verticalAlignment = Alignment.CenterVertically, content = actions) },
        )
        if (subtitle != null) {
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = GoatTheme.colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
            )
        }
    }
}

@Composable
private fun PullRequestHeaderTitle(title: String, subtitle: String?, alignment: Alignment.Horizontal) {
    val tr = appCopy()
    Column(horizontalAlignment = alignment) {
        GoatHeaderTitle(text = tr.phrase(title))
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
}

/** Lane A4's header circle button (iOS shape) inside a 48dp touch target. */
@Composable
fun PullRequestCircleButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    selected: Boolean = false,
    destructive: Boolean = false,
) {
    val tr = appCopy()
    GoatHeaderCircleButton(
        icon = icon,
        contentDescription = tr(contentDescription),
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
        selected = selected,
        destructive = destructive,
    )
}

/** A header circle that opens a [GoatMenu]. Hidden when [items] is empty (no control that does nothing). */
@Composable
fun PullRequestMenuButton(
    contentDescription: String,
    items: List<PullRequestMenuItem>,
    onSelect: (PullRequestMenuItem) -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector = Icons.Rounded.MoreVert,
    title: String? = null,
) {
    val tr = appCopy()
    if (items.isEmpty()) return
    GoatHeaderMenuButton(
        icon = icon,
        contentDescription = tr(contentDescription),
        items = items.map { it.toGoatMenuAction(tr::phrase, onSelect) },
        modifier = modifier,
        title = title,
    )
}

/** The shared menu for callers that anchor it to their own control. */
@Composable
fun PullRequestMenu(
    expanded: Boolean,
    items: List<PullRequestMenuItem>,
    onDismiss: () -> Unit,
    onSelect: (PullRequestMenuItem) -> Unit,
    title: String? = null,
) {
    val tr = appCopy()
    GoatMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        items = items.map { it.toGoatMenuAction(tr::phrase, onSelect) },
        title = title,
    )
}

/** RN EmptyState (`PullRequests--empty-no-remote.png`): centered bold title, muted detail, optional action. */
@Composable
fun PullRequestEmptyState(
    title: String,
    detail: String?,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val tr = appCopy()
    Column(
        modifier.fillMaxWidth().padding(start = 32.dp, end = 32.dp, top = 72.dp, bottom = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            tr(title),
            style = MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.SemiBold),
            color = GoatTheme.colors.foreground,
            textAlign = TextAlign.Center,
            modifier = Modifier.semantics { heading() },
        )
        if (detail != null) {
            Text(
                tr.phrase(detail),
                style = MaterialTheme.typography.bodyLarge,
                color = GoatTheme.colors.foregroundMuted,
                textAlign = TextAlign.Center,
                modifier = Modifier.widthIn(max = 300.dp),
            )
        }
        if (actionLabel != null && onAction != null) {
            TextButton(onClick = onAction) {
                Text(tr(actionLabel), style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
            }
        }
    }
}

/** A rounded card group (RN PullRequestCardGroup) on lane A4's GoatCard. */
@Composable
fun PullRequestCardGroup(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    GoatCard(modifier = modifier.fillMaxWidth(), contentPadding = PaddingValues(0.dp), content = content)
}

/** Open, Draft, Merged or Closed pill with WCAG 2.2 AA (>= 4.5:1) PR state tokens. */
@Composable
fun PullRequestStatePill(state: PullRequestState, isDraft: Boolean, modifier: Modifier = Modifier) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val (label, tone) = when {
        state == PullRequestState.MERGED -> "Merged" to si.goat.mobile.features.prs.data.PullRequestStateTone.MERGED
        state == PullRequestState.CLOSED -> "Closed" to si.goat.mobile.features.prs.data.PullRequestStateTone.CLOSED
        isDraft -> "Draft" to si.goat.mobile.features.prs.data.PullRequestStateTone.DRAFT
        else -> "Open" to si.goat.mobile.features.prs.data.PullRequestStateTone.OPEN
    }
    val badge = pullRequestStateBadgeColors(colors, tone)
    Text(
        tr.phrase(label),
        style = MaterialTheme.typography.labelMedium,
        color = badge.foreground,
        modifier = modifier
            .clip(RoundedCornerShape(50))
            .background(badge.background)
            .padding(horizontal = 8.dp, vertical = 2.dp),
    )
}

/** Pull request copy uses the same sentence catalog as the rest of the app. */
typealias PullRequestTranslator = CopyTranslator

@Composable
internal fun pullRequestTranslator(): PullRequestTranslator = appCopy()
