package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.hairline
import si.goat.mobile.designsystem.theme.iconMuted

/**
 * Hairline separator in the subtle border ink (`border` at 70%), horizontal by default or vertical
 * between panes. [startInset] indents a horizontal line past a row's leading content.
 *
 * Mirrors the iOS inset row separators (`RNInsetListSection`, `WorkspaceCardPrimitives.swift:25-28,
 * :102-156`) and the split-view column rule. Android draws it 0.5dp; decorative for TalkBack.
 */
@Composable
fun GoatHairline(
    modifier: Modifier = Modifier,
    vertical: Boolean = false,
    startInset: Dp = 0.dp,
) {
    val color = GoatTheme.colors.hairline
    if (vertical) {
        Box(modifier = modifier.fillMaxHeight().width(GoatLayout.HairlineWidth).background(color))
    } else {
        Box(
            modifier = modifier
                .fillMaxWidth()
                .padding(start = startInset)
                .height(GoatLayout.HairlineWidth)
                .background(color),
        )
    }
}

/**
 * Loading placeholder: [label], then [rowCount] neutral skeleton cards of three bars each. Not
 * scrollable itself, so it can sit inside a list.
 *
 * Mirrors iOS `GoatLoadingSkeletonView` (`GoatChromeComponents.swift:647-688`): bars 180x14,
 * full x12 and 110x12 at 6pt radius in `groupedCard`, cards with 14pt padding and the card style.
 * TalkBack reads one node with [label].
 *
 * Android deviation: no spinner beside the label (iOS shows a `ProgressView`). The skeleton bars
 * carry the loading state, and an endless spinner never settles in the headless Robolectric renders
 * other lanes take of their screens (it ran the render JVM out of memory).
 */
@Composable
fun GoatLoadingSkeleton(
    label: String,
    modifier: Modifier = Modifier,
    rowCount: Int = 3,
) {
    val colors = GoatTheme.colors
    val bar = RoundedCornerShape(6.dp)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(GoatLayout.ScreenHorizontalPadding)
            .clearAndSetSemantics { contentDescription = label },
        verticalArrangement = Arrangement.spacedBy(GoatLayout.SectionSpacing),
    ) {
        Text(
            text = label,
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(bottom = 4.dp),
        )
        repeat(rowCount.coerceAtLeast(0)) {
            GoatCard(modifier = Modifier.fillMaxWidth()) {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Box(Modifier.width(180.dp).height(14.dp).background(colors.groupedCard, bar))
                    Box(Modifier.fillMaxWidth().height(12.dp).background(colors.groupedCard, bar))
                    Box(Modifier.width(110.dp).height(12.dp).background(colors.groupedCard, bar))
                }
            }
        }
    }
}

/**
 * Recoverable error: a warning glyph, title, message and a primary Retry with an optional
 * secondary action, centred without a card.
 *
 * Mirrors iOS `GoatErrorStateView` (`GoatChromeComponents.swift:691-742`): 26pt warning glyph,
 * row-title heading, caption message capped at 310pt, 12pt spacing and 24pt padding.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun GoatErrorState(
    title: String,
    message: String,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
    retryLabel: String = "Retry",
    icon: ImageVector = Icons.Rounded.WarningAmber,
    secondaryLabel: String? = null,
    onSecondary: (() -> Unit)? = null,
    iconTint: androidx.compose.ui.graphics.Color = GoatTheme.colors.warning,
    /** What a screen reader says for Retry when the bare word does not say what is tried again. */
    retryDescription: String? = null,
) {
    GoatCenteredState(
        icon = icon,
        iconSize = 26.dp,
        iconTint = iconTint,
        title = title,
        message = message,
        messageMaxWidth = 310.dp,
        modifier = modifier,
    ) {
        // Wraps to a second line when both do not fit (narrow window, large font) instead of
        // squeezing the secondary action.
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            GoatPrimaryButton(
                text = retryLabel, onClick = onRetry,
                modifier = if (retryDescription == null) Modifier else Modifier.semantics { contentDescription = retryDescription },
            )
            if (secondaryLabel != null && onSecondary != null) {
                GoatSecondaryButton(text = secondaryLabel, onClick = onSecondary)
            }
        }
    }
}

/**
 * Empty state: why the surface is empty and the next concrete action.
 *
 * Mirrors iOS `GoatEmptyStateView` (`GoatChromeComponents.swift:745-793`): 28pt `iconMuted`
 * glyph, row-title heading, caption subtitle capped at 290pt and an optional primary action.
 */
@Composable
fun GoatEmptyState(
    icon: ImageVector,
    title: String,
    subtitle: String,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    GoatCenteredState(
        icon = icon,
        iconSize = 28.dp,
        iconTint = GoatTheme.colors.iconMuted,
        title = title,
        message = subtitle,
        messageMaxWidth = 290.dp,
        modifier = modifier,
    ) {
        if (actionLabel != null && onAction != null) {
            GoatPrimaryButton(text = actionLabel, onClick = onAction)
        }
    }
}

@Composable
private fun GoatCenteredState(
    icon: ImageVector,
    iconSize: Dp,
    iconTint: androidx.compose.ui.graphics.Color,
    title: String,
    message: String,
    messageMaxWidth: Dp,
    modifier: Modifier,
    actions: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth().padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(imageVector = icon, contentDescription = null, tint = iconTint, modifier = Modifier.size(iconSize))
        Text(
            text = title,
            style = GoatType.RowTitle,
            color = colors.foreground,
            textAlign = TextAlign.Center,
            modifier = Modifier.semantics { heading() },
        )
        Text(
            text = message,
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
            modifier = Modifier.widthIn(max = messageMaxWidth),
        )
        actions()
    }
}
