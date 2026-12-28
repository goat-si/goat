package si.goat.mobile.features.git

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material.icons.rounded.ArrowCircleUp
import androidx.compose.material.icons.rounded.CheckCircleOutline
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.DomainButton
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.DomainKit
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.sheet

private val GIT_SHEET_ROUTE_NAMES = setOf(
    GoatRouteName.GitOverview,
    GoatRouteName.GitCommit,
    GoatRouteName.GitBranches,
    GoatRouteName.GitConfirm,
)

/** Pops any stacked Git sheets so the user returns to the underlying Thread route (RN `useReturnToThread`). */
internal fun returnToThreadFromGitSheets(navigator: GoatNavigator) {
    while (navigator.topRoute?.name in GIT_SHEET_ROUTE_NAMES) {
        if (!navigator.goBack()) break
    }
}

/** Mirrors RN `menuItemIconName` (`features/threads/git/gitSheetComponents.tsx:54-60`). */
internal fun gitMenuItemIcon(icon: GitMenuItemIcon): ImageVector = when (icon) {
    GitMenuItemIcon.COMMIT -> Icons.Rounded.CheckCircleOutline
    GitMenuItemIcon.PUSH -> Icons.Rounded.ArrowCircleUp
    GitMenuItemIcon.PR -> Icons.AutoMirrored.Rounded.OpenInNew
}

/**
 * Mirrors RN `GitActionFailure` (`features/threads/git/gitSheetComponents.tsx:28-52`):
 * shown inside any open Git sheet when an action failed for this thread.
 */
@Composable
internal fun GitActionFailureCard(
    notification: GitActionNotification?,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (notification == null || !notification.isError) return
    val colors = GoatTheme.colors
    val dismissLabel = stringResource(R.string.a8_git_dismiss)
    val description = notification.description?.resolve()
    Surface(
        shape = RoundedCornerShape(18.dp),
        color = colors.dangerSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
        modifier = modifier
            .fillMaxWidth()
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = notification.title.resolve(),
                style = MaterialTheme.typography.titleMedium,
                color = colors.danger,
            )
            if (!description.isNullOrBlank()) {
                GoatSelectionContainer {
                    Text(
                        text = description,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Box(
                modifier = Modifier
                    .heightIn(min = DomainKit.ControlMinSize)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = dismissLabel }
                    .padding(end = 16.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    text = dismissLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
            }
        }
    }
}

/**
 * RN Git modal sheet header (`GitOverview--sheet-default.png` & `GitBranches--default-main-only.png`):
 * centered top grabber pill, left circular close `X` button, centered bold title + optional centered
 * muted subtitle, and a symmetrical trailing slot so the title stays optically centered.
 */
@Composable
internal fun GitModalSheetHeader(
    title: String,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    closeLabel: String = stringResource(R.string.action_close),
    showGrabber: Boolean = false,
    trailing: (@Composable RowScope.() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth()) {
        if (showGrabber) {
            GoatSheetGrabber()
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .padding(horizontal = 11.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatHeaderCircleButton(
                icon = Icons.Rounded.Close,
                contentDescription = closeLabel,
                onClick = onClose,
            )
            Column(
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(1.dp),
            ) {
                Text(
                    text = title,
                    style = GoatType.HeaderTitle,
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
                if (!subtitle.isNullOrBlank()) {
                    Text(
                        text = subtitle,
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            Box(
                modifier = Modifier.defaultMinSize(minWidth = GoatLayout.MinTouchTarget),
                contentAlignment = Alignment.CenterEnd,
            ) {
                if (trailing != null) {
                    Row(verticalAlignment = Alignment.CenterVertically, content = trailing)
                } else {
                    Spacer(modifier = Modifier.size(GoatLayout.MinTouchTarget))
                }
            }
        }
    }
}

/**
 * Elevated rounded action card matching RN `GitOverview--sheet-default.png` (`ListSection`).
 */
@Composable
internal fun GitOverviewSectionCard(
    modifier: Modifier = Modifier,
    title: String? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (title != null) {
            Text(
                text = title,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foregroundMuted,
                modifier = Modifier
                    .padding(horizontal = 12.dp)
                    .semantics { heading() },
            )
        }
        Surface(
            shape = RoundedCornerShape(22.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.fillMaxWidth(), content = content)
        }
    }
}

/**
 * 2-line Git overview action row matching RN `GitOverview--sheet-default.png`:
 * monochrome leading icon, title + multi-line subtitle, and trailing chevron `>`.
 * Preserves the `"$label, $description"` merged accessibility label expected by Git render tests.
 */
@Composable
internal fun GitOverviewActionRow(
    label: String,
    icon: ImageVector,
    modifier: Modifier = Modifier,
    description: String? = null,
    enabled: Boolean = true,
    showChevron: Boolean = true,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val spoken = listOfNotNull(label, description).joinToString(", ")
    Row(
        modifier = modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 64.dp)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = spoken }
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = if (enabled) colors.icon else colors.foregroundTertiary,
            modifier = Modifier.size(22.dp),
        )
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = label,
                style = GoatType.RowTitle,
                color = if (enabled) colors.foreground else colors.foregroundTertiary,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (!description.isNullOrBlank()) {
                Text(
                    text = description,
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (showChevron) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
internal fun GitOverviewRowDivider() {
    HorizontalDivider(
        modifier = Modifier.padding(start = 52.dp),
        color = GoatTheme.colors.divider,
        thickness = GoatLayout.HairlineWidth,
    )
}

/** Grouped card container matching RN `GitBranches--default-main-only.png` (`rounded-[20px] border bg-card`). */
@Composable
internal fun GitSheetCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

/** Uppercase tracked section label inside a [GitSheetCard] (`NEW BRANCH`, `NEW WORKTREE`). */
@Composable
internal fun GitSheetCardSectionLabel(
    text: String,
    modifier: Modifier = Modifier,
) {
    Text(
        text = text.uppercase(),
        style = MaterialTheme.typography.labelMedium.copy(
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.8.sp,
        ),
        color = GoatTheme.colors.foregroundMuted,
        modifier = modifier.semantics { heading() },
    )
}

/** Text input resting inside a [GitSheetCard] (`rounded-[18px] border`). */
@Composable
internal fun GitSheetTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    accessibilityLabel: String,
    modifier: Modifier = Modifier,
    singleLine: Boolean = true,
    minLines: Int = 1,
    enabled: Boolean = true,
    useSubtleBackground: Boolean = false,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(18.dp)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = singleLine,
        minLines = minLines,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.focus),
        modifier = modifier
            .fillMaxWidth()
            .semantics { contentDescription = accessibilityLabel },
        decorationBox = { inner ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(shape)
                    .background(if (useSubtleBackground) colors.groupedCard else colors.sheet)
                    .border(GoatTokens.BorderWidth, colors.border, shape)
                    .heightIn(min = if (minLines > 1) 96.dp else DomainKit.ControlMinSize)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                contentAlignment = if (minLines > 1) Alignment.TopStart else Alignment.CenterStart,
            ) {
                if (value.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundTertiary,
                    )
                }
                inner()
            }
        },
    )
}

/**
 * Centered inline monochrome action matching `+ Create & checkout` and `Create worktree` in
 * `GitBranches--default-main-only.png`.
 */
@Composable
internal fun GitInlineActionButton(
    label: String,
    icon: ImageVector,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    loading: Boolean = false,
) {
    val colors = GoatTheme.colors
    val active = enabled && !loading
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = DomainKit.ControlMinSize)
            .clip(CircleShape)
            .alpha(if (active) 1f else 0.55f)
            .clickable(enabled = active, role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = label }
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        if (loading) {
            CircularProgressIndicator(
                modifier = Modifier.size(18.dp),
                color = colors.foreground,
                strokeWidth = 2.dp,
            )
            Spacer(modifier = Modifier.width(8.dp))
        } else {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(8.dp))
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            color = colors.foreground,
            maxLines = 1,
        )
    }
}

/** Full-width sheet action button matching RN `SheetActionButton`. */
@Composable
internal fun GitSheetActionButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    tone: DomainButtonTone = DomainButtonTone.Secondary,
    enabled: Boolean = true,
    loading: Boolean = false,
) {
    DomainButton(
        label = label,
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        tone = tone,
        enabled = enabled,
        loading = loading,
        icon = icon,
    )
}

/**
 * Mirrors RN `LinkedPullRequestList` (`features/threads/LinkedPullRequestList.tsx`) inside `GitOverviewSheet`.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun GitLinkPullRequestDialog(
    terminology: ChangeRequestTerminology,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    var input by remember { mutableStateOf("") }
    val singular = stringResource(terminology.singularRes)
    val placeholder = stringResource(R.string.a8_git_link_dialog_placeholder, capitalizeTerm(singular))
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.a8_git_link_cr, singular)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.a8_git_link_dialog_prompt, singular))
                GitSheetTextField(
                    value = input,
                    onValueChange = { input = it },
                    placeholder = placeholder,
                    accessibilityLabel = placeholder,
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val trimmed = input.trim()
                    if (trimmed.isNotEmpty()) onConfirm(trimmed)
                },
                enabled = input.trim().isNotEmpty(),
            ) {
                Text(stringResource(R.string.a8_git_link_button))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.a8_git_cancel)) }
        },
    )
}

@Composable
internal fun GitSimpleAlertDialog(
    title: String,
    message: String,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(message) },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.a8_git_ok)) }
        },
    )
}

internal val PullIcon: ImageVector = Icons.Rounded.ArrowCircleDown
