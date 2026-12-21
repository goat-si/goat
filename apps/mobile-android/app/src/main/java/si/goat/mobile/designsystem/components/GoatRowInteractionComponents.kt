package si.goat.mobile.designsystem.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import java.util.Locale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.roundToInt
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val SWIPE_ACTION_SLOT_WIDTH = 68.dp
private val SWIPE_FULL_EXTRA_THRESHOLD = 48.dp

/** Non-State holder updated in a single measure pass without invalidating composition. */
private class SwipeRowMetrics {
    var widthPx: Float = 0f
}

/** Action spec for [GoatSwipeActionRow] matching RN `ThreadSwipeAction` (`thread-swipe-actions.tsx:66-81`). */
data class GoatSwipeActionSpec(
    val label: String,
    val icon: ImageVector,
    val accessibilityLabel: String,
    val destructive: Boolean = false,
    val isPrimary: Boolean = true,
    val onClick: () -> Unit,
)

/**
 * Shared left-swipe-only action row matching RN `ThreadSwipeable`
 * (`features/home/thread-swipe-actions.tsx:48-133,882-954`) and native iOS trailing swipe geometry.
 *
 * Right swipe is clamped at 0 so right swipes do nothing. Swiping left reveals the trailing tray;
 * full left swipe beyond the threshold commits [primaryAction] directly with a light haptic tap.
 */
@Composable
fun GoatSwipeActionRow(
    enabled: Boolean,
    primaryAction: GoatSwipeActionSpec?,
    secondaryAction: GoatSwipeActionSpec?,
    compact: Boolean,
    revealed: Boolean,
    onRevealedChange: (Boolean) -> Unit,
    onFullSwipeCommit: () -> Unit,
    modifier: Modifier = Modifier,
    secondaryOverlay: (@Composable () -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val canSwipe = enabled && (primaryAction != null || secondaryAction != null)
    if (!canSwipe) {
        Box(modifier = modifier.fillMaxWidth()) { content() }
        return
    }

    val colors = GoatTheme.colors
    val haptics = LocalGoatHaptics.current
    val density = LocalDensity.current
    val slotCount = (if (primaryAction != null) 1 else 0) + (if (secondaryAction != null) 1 else 0)
    val revealWidthDp = SWIPE_ACTION_SLOT_WIDTH * slotCount
    val revealWidthPx = with(density) { revealWidthDp.toPx() }
    val extraThresholdPx = with(density) { SWIPE_FULL_EXTRA_THRESHOLD.toPx() }

    val metrics = remember { SwipeRowMetrics() }
    var offsetPx by remember(revealed, revealWidthPx) {
        mutableFloatStateOf(if (revealed) -revealWidthPx else 0f)
    }
    var fullSwipeArmed by remember(revealed, revealWidthPx) {
        mutableStateOf(false)
    }

    fun fullSwipeThresholdPx(): Float =
        maxOf(revealWidthPx + extraThresholdPx, metrics.widthPx * 0.48f)

    val dragState = rememberDraggableState { delta ->
        val thresholdPx = fullSwipeThresholdPx()
        val maxLeftDragPx = if (primaryAction != null) {
            maxOf(thresholdPx + extraThresholdPx, revealWidthPx)
        } else {
            revealWidthPx
        }
        val next = (offsetPx + delta).coerceIn(-maxLeftDragPx, 0f)
        offsetPx = next
        val armed = primaryAction != null && -next >= thresholdPx
        if (armed != fullSwipeArmed) {
            fullSwipeArmed = armed
            if (armed) haptics.lightTap()
        }
    }

    Box(modifier = modifier.fillMaxWidth()) {
        if (offsetPx < -1f || revealed) {
            Box(modifier = Modifier.matchParentSize()) {
                Row(
                    modifier = Modifier
                        .align(Alignment.CenterEnd)
                        .fillMaxHeight()
                        .width(revealWidthDp)
                        .background(colors.groupedCard),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (primaryAction != null) {
                        SwipeActionTrayButton(
                            spec = primaryAction,
                            compact = compact,
                            armed = fullSwipeArmed,
                            onClick = {
                                offsetPx = 0f
                                onRevealedChange(false)
                                primaryAction.onClick()
                            },
                            modifier = Modifier
                                .width(SWIPE_ACTION_SLOT_WIDTH)
                                .fillMaxHeight(),
                        )
                    }
                    if (secondaryAction != null) {
                        Box(
                            modifier = Modifier
                                .width(SWIPE_ACTION_SLOT_WIDTH)
                                .fillMaxHeight(),
                            contentAlignment = Alignment.Center,
                        ) {
                            SwipeActionTrayButton(
                                spec = secondaryAction,
                                compact = compact,
                                armed = false,
                                onClick = secondaryAction.onClick,
                                modifier = Modifier.fillMaxWidth().fillMaxHeight(),
                            )
                            secondaryOverlay?.invoke()
                        }
                    }
                }
            }
        }

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .offset { IntOffset(offsetPx.roundToInt(), 0) }
                .layout { measurable, constraints ->
                    val placeable = measurable.measure(constraints)
                    metrics.widthPx = placeable.width.toFloat()
                    layout(placeable.width, placeable.height) {
                        placeable.placeRelative(0, 0)
                    }
                }
                .draggable(
                    state = dragState,
                    orientation = Orientation.Horizontal,
                    onDragStopped = {
                        val currentLeft = -offsetPx
                        val thresholdPx = fullSwipeThresholdPx()
                        when {
                            primaryAction != null && currentLeft >= thresholdPx -> {
                                offsetPx = 0f
                                fullSwipeArmed = false
                                onRevealedChange(false)
                                onFullSwipeCommit()
                            }
                            currentLeft >= revealWidthPx * 0.45f -> {
                                offsetPx = -revealWidthPx
                                fullSwipeArmed = false
                                onRevealedChange(true)
                            }
                            else -> {
                                offsetPx = 0f
                                fullSwipeArmed = false
                                onRevealedChange(false)
                            }
                        }
                    },
                ),
        ) {
            content()
        }
    }
}

@Composable
private fun SwipeActionTrayButton(
    spec: GoatSwipeActionSpec,
    compact: Boolean,
    armed: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val circleSize = if (compact) 28.dp else 36.dp
    val iconSize = if (compact) 14.dp else 16.dp
    val badgeBg = when {
        spec.destructive -> colors.danger
        spec.isPrimary -> colors.primary
        else -> colors.card
    }
    val iconTint = when {
        spec.destructive -> colors.onPrimary
        spec.isPrimary -> colors.onPrimary
        else -> colors.foreground
    }
    val labelTint = when {
        spec.destructive -> colors.danger
        armed || spec.isPrimary -> colors.foreground
        else -> colors.foregroundMuted
    }

    Column(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = spec.accessibilityLabel
            }
            .padding(horizontal = 4.dp, vertical = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Box(
            modifier = Modifier
                .size(circleSize)
                .clip(CircleShape)
                .background(badgeBg),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = spec.icon,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(iconSize),
            )
        }
        val config = LocalConfiguration.current
        val locale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
        Text(
            text = spec.label,
            style = MaterialTheme.typography.labelMedium.copy(
                fontSize = 12.sp,
                lineHeight = 18.sp,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium, locale),
            ),
            color = labelTint,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = if (compact) 2.dp else 4.dp),
        )
    }
}

/**
 * Shared floating undo toast matching RN `Toast` (`components/ui/Toast.tsx:46-180`) and
 * `ThreadUndoNotice` (`features/home/ThreadUndoNotice.tsx:86-99`). Supports swipe-to-dismiss.
 */
@Composable
fun GoatUndoToast(
    message: String,
    actionLabel: String = "Undo",
    onAction: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val density = LocalDensity.current
    val dismissThresholdPx = with(density) { 72.dp.toPx() }
    var dragOffsetPx by remember(message) { mutableFloatStateOf(0f) }

    val dragState = rememberDraggableState { delta ->
        dragOffsetPx += delta
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 4.dp,
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 12.dp)
            .offset { IntOffset(dragOffsetPx.roundToInt(), 0) }
            .draggable(
                state = dragState,
                orientation = Orientation.Horizontal,
                onDragStopped = {
                    if (abs(dragOffsetPx) >= dismissThresholdPx) {
                        onDismiss()
                    } else {
                        dragOffsetPx = 0f
                    }
                },
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .padding(horizontal = 14.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.CheckCircle,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
            Text(
                text = message,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = colors.primary,
                modifier = Modifier
                    .heightIn(min = 36.dp)
                    .clickable(role = Role.Button, onClick = onAction),
            ) {
                Box(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = actionLabel,
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.onPrimary,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/**
 * Shared recessed segmented control matching RN `SegmentedControl`
 * (`features/threads/CustomSnoozeSheet.android.tsx:140-160,217`) and native iOS segmented pills.
 */
@Composable
fun <T> GoatSegmentedControl(
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(colors.groupedCard)
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        options.forEach { (value, label) ->
            val isSelected = value == selected
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 40.dp)
                    .clip(RoundedCornerShape(9.dp))
                    .background(if (isSelected) colors.card else Color.Transparent)
                    .semantics(mergeDescendants = true) {
                        this.selected = isSelected
                    }
                    .clickable(role = Role.Tab, onClick = { onSelect(value) })
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelLarge.copy(
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                    ),
                    color = if (isSelected) colors.foreground else colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
