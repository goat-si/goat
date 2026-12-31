package si.goat.mobile.designsystem.components

import si.goat.mobile.designsystem.l10n.threadCopy
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatGlass
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.dockSelectedPill
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

private const val DOCK_PILL_ANIMATION_MS = 220
private val DockLabelInset = 2.dp
private val OverflowItemWidth = 64.dp

/**
 * Tab descriptor for [GoatCapsuleDock], mirroring an item in iOS `WorkspaceTabStrip`
 * (`WorkspaceRetainedSlots.swift:52-140`).
 */
@Immutable
data class GoatDockItem(
    val key: String,
    val label: String,
    val icon: @Composable (tint: Color) -> Unit,
    val showsAttentionDot: Boolean = false,
    val accessibilityLabel: String = label,
    /** TalkBack state read while [showsAttentionDot] is on, so the dot is never visual-only. */
    val attentionLabel: String = "Needs attention",
)

/**
 * Optional quick-composer row above the tab strip in [GoatCapsuleDock], mirroring the composer
 * button in iOS `WorkspaceMuseDock` (`WorkspaceMuseDock.swift:17-42`).
 */
@Immutable
data class GoatDockComposer(val placeholder: String, val field: GoatDockField? = null, val onClick: () -> Unit)

/** The composer row takes words in place. Its plus is [GoatDockComposer.onClick]. */
data class GoatDockField(val text: String, val onChange: (String) -> Unit, val onFocus: (Boolean) -> Unit, val onSend: () -> Unit)

/**
 * Floating bottom capsule dock with an optional quick-composer trigger row over a sliding-pill
 * tab strip.
 *
 * Mirrors iOS `WorkspaceMuseDock` (`WorkspaceMuseDock.swift:10-58`) and `WorkspaceTabStrip`
 * (`WorkspaceRetainedSlots.swift:52-140`):
 * - Outer surface uses [goatFloatingSurface] with [GoatRadius.Dock] (30dp) when standalone or
 *   [GoatRadius.DockWithComposer] (28dp) when carrying [composer] (`WorkspaceMuseDock.swift:56`),
 *   inner padding [GoatLayout.DockPadding] (7dp, `:53`), and row spacing
 *   [GoatLayout.DockRowSpacing] (6dp, `:16`).
 * - Optional [composer] row is a bordered capsule filled with `screen` at
 *   [GoatGlass.ComposerRowAlphaDark]/[GoatGlass.ComposerRowAlphaLight] (`:35-38`).
 * - Selected tab pill slides horizontally over 220ms (`WorkspaceRetainedSlots.swift:66`,
 *   `.snappy(duration: 0.22)`), with `dockSelectedPill` fill, [goatGlassHighlight] rim, and
 *   [goatDropShadow] (`:88-94`). Passing `selectedKey = null` hides the pill (e.g. while
 *   Settings is open, `:46`).
 *
 * Android deviations: uses Material press ripples instead of `.buttonStyle(.plain)`, exposes
 * TalkBack `selectableGroup` / `Role.Tab` semantics, keeps the 48dp touch floor, and draws the
 * translucent floating chrome tint without a backdrop blur.
 */
@Composable
fun GoatCapsuleDock(
    items: List<GoatDockItem>,
    selectedKey: String?,
    onSelect: (GoatDockItem) -> Unit,
    modifier: Modifier = Modifier,
    composer: GoatDockComposer? = null,
) {
    val colors = GoatTheme.colors
    val dockShape = RoundedCornerShape(
        if (composer == null) GoatRadius.Dock else GoatRadius.DockWithComposer,
    )

    Column(
        modifier = modifier
            .goatFloatingSurface(colors = colors, shape = dockShape)
            .padding(GoatLayout.DockPadding),
        verticalArrangement = Arrangement.spacedBy(GoatLayout.DockRowSpacing),
    ) {
        if (composer != null) {
            GoatDockComposerRow(composer = composer)
        }

        if (items.isNotEmpty()) {
            GoatDockTabStrip(
                items = items,
                selectedKey = selectedKey,
                onSelect = onSelect,
            )
        }
    }
}

@Composable
private fun GoatDockComposerRow(composer: GoatDockComposer) {
    val colors = GoatTheme.colors
    val field = composer.field
    val shape = RoundedCornerShape(GoatLayout.MinTouchTarget / 2)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .clip(shape)
            .background(colors.screen.copy(alpha = if (colors.isDark) GoatGlass.ComposerRowAlphaDark else GoatGlass.ComposerRowAlphaLight), shape)
            .border(GoatLayout.BorderWidth, colors.border, shape)
            .then(
                if (field != null) Modifier else Modifier
                    .semantics { contentDescription = composer.placeholder }
                    .clickable(role = Role.Button, onClick = composer.onClick),
            ),
        verticalAlignment = Alignment.Bottom,
    ) {
        val plusLabel = threadCopy()("Add to message")
        Box(
            modifier = Modifier.size(GoatLayout.MinTouchTarget).then(
                if (field == null) Modifier else Modifier.clip(CircleShape).semantics { contentDescription = plusLabel }.clickable(role = Role.Button, onClick = composer.onClick),
            ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Rounded.Add, contentDescription = null, tint = colors.icon, modifier = Modifier.size(GoatLayout.HeaderIconSize))
        }
        val placeholder: @Composable () -> Unit = {
            Text(composer.placeholder, style = GoatType.DockComposer, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        val textArea = Modifier.weight(1f).heightIn(min = GoatLayout.MinTouchTarget).wrapContentHeight().padding(vertical = 12.dp).padding(end = 12.dp)
        if (field == null) {
            Box(textArea) { placeholder() }
        } else {
            BasicTextField(
                value = field.text,
                onValueChange = field.onChange,
                maxLines = 4,
                textStyle = GoatType.DockComposer.copy(color = colors.foreground),
                cursorBrush = SolidColor(colors.focus),
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                modifier = textArea.onFocusChanged { field.onFocus(it.isFocused) }.semantics { contentDescription = composer.placeholder },
                decorationBox = { inner -> Box { if (field.text.isEmpty()) placeholder(); inner() } },
            )
            if (field.text.isNotBlank()) {
                GoatComposerSendButton(true, isRunning = false, onSend = field.onSend, onStop = {}, sendContentDescription = threadCopy()("Send message"), sendChoice = null)
            }
        }
    }
}

@Composable
private fun GoatDockTabStrip(
    items: List<GoatDockItem>,
    selectedKey: String?,
    onSelect: (GoatDockItem) -> Unit,
) {
    val colors = GoatTheme.colors
    val selectedIndex = if (selectedKey == null) {
        -1
    } else {
        items.indexOfFirst { it.key == selectedKey }
    }

    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        // Equal slots while each keeps the 48dp floor; below that the strip scrolls sideways.
        val shareWidth = maxWidth / items.size
        val overflows = shareWidth < GoatLayout.MinTouchTarget
        // Overflowing tabs take 64dp so the label and the attention dot fit inside the pill clip.
        val itemWidth = if (overflows) OverflowItemWidth else shareWidth
        val fittingLabel = fittingLabelStyle(
            labels = items.map { it.label },
            style = GoatType.DockLabel.copy(fontWeight = FontWeight.Medium),
            width = itemWidth - DockLabelInset * 2,
            // The pill is round, so a name at the edge would lose its corner.
            shrunkInset = 6.dp,
        )

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .then(if (overflows) Modifier.horizontalScroll(rememberScrollState()) else Modifier),
        ) {
            if (selectedIndex >= 0) {
                val pillOffsetX by animateDpAsState(
                    targetValue = itemWidth * selectedIndex,
                    animationSpec = tween(durationMillis = DOCK_PILL_ANIMATION_MS),
                    label = "goatDockSelectedPillOffset",
                )
                val pillShadowAlpha = if (colors.isDark) {
                    GoatGlass.PillShadowAlphaDark
                } else {
                    GoatGlass.PillShadowAlphaLight
                }

                Box(modifier = Modifier.matchParentSize()) {
                    Box(
                        modifier = Modifier
                            .offset { IntOffset(pillOffsetX.roundToPx(), 0) }
                            .width(itemWidth)
                            .fillMaxHeight()
                            .goatDropShadow(
                                shape = CircleShape,
                                color = Color.Black.copy(alpha = pillShadowAlpha),
                                radius = GoatGlass.PillShadowRadius,
                                offsetY = GoatGlass.PillShadowOffsetY,
                            )
                            .background(colors.dockSelectedPill, CircleShape)
                            .goatGlassHighlight(colors, CircleShape),
                    )
                }
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .selectableGroup(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                items.forEachIndexed { index, item ->
                    val isSelected = index == selectedIndex
                    val glyphTint = if (isSelected) colors.icon else colors.iconMuted
                    val labelColor = if (isSelected) colors.foreground else colors.foregroundMuted
                    val labelStyle = if (isSelected) fittingLabel else fittingLabel.copy(fontWeight = GoatType.DockLabel.fontWeight)

                    Column(
                        modifier = Modifier
                            .width(itemWidth)
                            .sizeIn(
                                minWidth = GoatLayout.MinTouchTarget,
                                minHeight = GoatLayout.DockItemMinHeight,
                            )
                            .clip(CircleShape)
                            .semantics {
                                contentDescription = item.accessibilityLabel
                                if (item.showsAttentionDot && item.attentionLabel.isNotEmpty()) stateDescription = item.attentionLabel
                            }
                            .selectable(
                                selected = isSelected,
                                role = Role.Tab,
                                onClick = { onSelect(item) },
                            )
                            .padding(vertical = 4.dp, horizontal = DockLabelInset),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                    ) {
                        Box(
                            modifier = Modifier.size(GoatLayout.DockGlyphSize),
                            contentAlignment = Alignment.Center,
                        ) {
                            item.icon(glyphTint)
                            if (item.showsAttentionDot) {
                                Box(
                                    modifier = Modifier
                                        .align(Alignment.TopEnd)
                                        .offset(x = 8.dp, y = (-4).dp)
                                        .size(GoatLayout.AttentionDotSize)
                                        .clip(CircleShape)
                                        .background(colors.attention),
                                )
                            }
                        }

                        Text(
                            text = item.label,
                            style = labelStyle,
                            color = labelColor,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            // The tab node already carries accessibilityLabel; avoid reading the label twice.
                            modifier = Modifier.clearAndSetSemantics { },
                        )
                    }
                }
            }
        }
    }
}
