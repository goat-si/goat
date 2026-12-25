package si.goat.mobile.designsystem.components

import android.content.ClipData
import android.net.Uri
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.content.MediaType
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

private val ExpandedFieldHorizontalPadding = 14.dp
// ComposerCapsuleLayout top pad: 6pt with staged attachments, else 10pt (ThreadComposerComponents.swift:243).
private val ExpandedFieldTopPaddingWithAccessory = 6.dp
private val ExpandedFieldTopPaddingDefault = 10.dp

// The compact rail never takes the editor's last 80dp (ThreadComposerComponents.swift:233).
private val CompactMinEditorWidth = 80.dp

// Expanded: the rail keeps 8pt clear of the action (:313) and the editor at least 36pt (:244).
private val RailGap = 8.dp

// A rail with less room than this, in split screen or on a cover display, takes the gap for the model name.
private val NarrowRailWidth = 120.dp
private val ExpandedMinEditorHeight = 36.dp
private val ExpandedFieldBottomGap = 4.dp
private val ComposerFieldVerticalPadding = 8.dp
private val SendArrowIconSize = 18.dp

// iOS attach glyph: .system(size: 20) (ThreadComposerComponents.swift:529).
private val AttachIconSize = 20.dp

/**
 * Floating composer capsule mirroring the native iOS composer bar in both 1-row compact and 2-row
 * expanded layouts.
 *
 * Mirrors iOS `ThreadComposerBarView.composerCapsule` (`ThreadComposerComponents.swift:464-499`) and
 * `ComposerCapsuleLayout` (`ThreadComposerComponents.swift:215-335`), whose four pieces are the attach
 * button ([leading]), the editor ([field]), the model phrase ([rail]) and Send or Stop ([action]):
 * - Keeps `GoatRadius.ComposerCompact` (27dp) in both modes (`:186`, `:466`), surface
 *   `GoatComposerStyle.surface(colors)` (`:183`), 1dp border at the iOS alphas (`:189`) and the
 *   outside shadow (`:190-192`).
 * - [action] is measured first and always keeps its size; [rail] gets what is left after the editor's
 *   80dp in compact mode (`:233`), so a long model phrase truncates instead of pushing Send out.
 * - Expanded: [field] on top (14dp side padding, top pad 10dp or 6dp with an [accessory], `:243`),
 *   the rail row below. Under a bounded height (keyboard open) the rail keeps its height first, then
 *   the [accessory] (staged attachments) and the editor share the rest; the editor scrolls inside it.
 * - One [Layout] repositions the pieces between modes without remounting [field] or dropping IME focus.
 *
 * Android deviation: 48dp row floor (iOS 44pt, `GoatTokens.swift:208`) and RTL-aware placement.
 */
@Composable
fun GoatComposerCapsule(
    leading: @Composable () -> Unit,
    field: @Composable () -> Unit,
    action: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    expanded: Boolean = false,
    rail: (@Composable RowScope.() -> Unit)? = null,
    accessory: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.ComposerCompact)
    val surface = GoatComposerStyle.surface(colors)
    val borderAlpha = if (colors.isDark) GoatComposerStyle.BorderAlphaDark else GoatComposerStyle.BorderAlphaLight
    val shadowAlpha = if (colors.isDark) GoatComposerStyle.ShadowAlphaDark else GoatComposerStyle.ShadowAlphaLight
    val shadowRadius = if (colors.isDark) GoatComposerStyle.ShadowRadiusDark else GoatComposerStyle.ShadowRadiusLight

    Box(
        modifier = modifier
            .goatDropShadow(
                shape = shape,
                color = Color.Black.copy(alpha = shadowAlpha),
                radius = shadowRadius,
                offsetY = GoatComposerStyle.ShadowOffsetY,
            )
            .clip(shape)
            .background(surface, shape)
            .border(width = GoatLayout.BorderWidth, color = colors.border.copy(alpha = borderAlpha), shape = shape)
            .padding(vertical = GoatLayout.ComposerVerticalPadding),
    ) {
        CompositionLocalProvider(LocalContentColor provides colors.foreground) {
            ComposerCapsuleLayout(
                expanded = expanded,
                leading = leading,
                field = field,
                action = action,
                rail = rail,
                accessory = accessory,
            )
        }
    }
}

@Composable
private fun ComposerCapsuleLayout(
    expanded: Boolean,
    leading: @Composable () -> Unit,
    field: @Composable () -> Unit,
    action: @Composable () -> Unit,
    rail: (@Composable RowScope.() -> Unit)?,
    accessory: (@Composable () -> Unit)?,
) {
    Layout(
        content = {
            Row(verticalAlignment = Alignment.CenterVertically) { leading() }
            Box(contentAlignment = Alignment.CenterStart) { field() }
            Box(contentAlignment = Alignment.Center) { action() }
            Row(verticalAlignment = Alignment.CenterVertically) { rail?.invoke(this) }
            Box { accessory?.invoke() }
        },
    ) { measurables, constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val boundedWidth = constraints.hasBoundedWidth
        val boundedHeight = constraints.hasBoundedHeight
        val maxWidth = constraints.maxWidth
        val rowMin = GoatLayout.MinTouchTarget.roundToPx()
        fun widthLeft(vararg used: Int): Int =
            if (boundedWidth) (maxWidth - used.sum()).coerceAtLeast(0) else Constraints.Infinity

        // The action first: it always keeps its size. The rail takes what the editor leaves.
        val leadingP = measurables[0].measure(loose)
        val actionP = measurables[2].measure(loose.copy(maxWidth = widthLeft(leadingP.width)))
        val railReserve = when {
            !expanded -> CompactMinEditorWidth.roundToPx()
            widthLeft(leadingP.width, actionP.width) < NarrowRailWidth.roundToPx() -> 0
            else -> RailGap.roundToPx()
        }
        val railP = measurables[3].measure(
            loose.copy(maxWidth = widthLeft(leadingP.width, actionP.width, railReserve)),
        )
        val railHeight = maxOf(rowMin, leadingP.height, actionP.height, railP.height)
        val hasAccessory = accessory != null
        val topPad = if (!expanded) 0 else if (hasAccessory) {
            ExpandedFieldTopPaddingWithAccessory.roundToPx()
        } else {
            ExpandedFieldTopPaddingDefault.roundToPx()
        }
        val gap = if (expanded) ExpandedFieldBottomGap.roundToPx() else 0
        val editorFloor = if (expanded) ExpandedMinEditorHeight.roundToPx() else 0
        val fullWidth = if (boundedWidth) maxWidth else 0

        // Then the accessory, after the rail and the editor's floor are set aside.
        val accessoryMaxHeight = if (boundedHeight) {
            (constraints.maxHeight - railHeight - topPad - gap - editorFloor).coerceAtLeast(0)
        } else {
            Constraints.Infinity
        }
        val accessoryP = measurables[4].measure(
            loose.copy(minWidth = fullWidth, maxHeight = accessoryMaxHeight),
        )

        // The editor gets the rest; under a bounded height it scrolls inside it.
        val fieldWidth = if (expanded) {
            widthLeft(ExpandedFieldHorizontalPadding.roundToPx() * 2)
        } else {
            widthLeft(leadingP.width, actionP.width, railP.width)
        }
        val fieldMaxHeight = if (boundedHeight) {
            val rows = if (expanded) railHeight else 0
            (constraints.maxHeight - accessoryP.height - topPad - gap - rows).coerceAtLeast(0)
        } else {
            Constraints.Infinity
        }
        val fieldP = measurables[1].measure(
            loose.copy(
                minWidth = if (boundedWidth) fieldWidth else 0,
                maxWidth = fieldWidth,
                maxHeight = fieldMaxHeight,
            ),
        )

        val width = if (boundedWidth) {
            maxWidth
        } else {
            maxOf(accessoryP.width, leadingP.width + fieldP.width + railP.width + actionP.width)
                .coerceIn(constraints.minWidth, constraints.maxWidth)
        }
        val rowTop: Int
        val height: Int
        if (expanded) {
            rowTop = accessoryP.height + topPad + fieldP.height + gap
            height = rowTop + railHeight
        } else {
            rowTop = accessoryP.height
            height = rowTop + maxOf(railHeight, fieldP.height)
        }
        val layoutHeight = height.coerceIn(constraints.minHeight, constraints.maxHeight)
        val rowHeight = if (expanded) railHeight else height - rowTop

        layout(width, layoutHeight) {
            accessoryP.placeRelative(0, 0)
            fun centerY(p: Placeable) = rowTop + (rowHeight - p.height) / 2
            leadingP.placeRelative(0, centerY(leadingP))
            val actionX = width - actionP.width
            actionP.placeRelative(actionX, centerY(actionP))
            if (expanded) {
                fieldP.placeRelative(ExpandedFieldHorizontalPadding.roundToPx(), accessoryP.height + topPad)
                railP.placeRelative(leadingP.width, centerY(railP))
            } else {
                fieldP.placeRelative(leadingP.width, rowTop + (rowHeight - fieldP.height) / 2)
                railP.placeRelative(actionX - railP.width, centerY(railP))
            }
        }
    }
}

/**
 * Plain attach ("+") button for the leading slot of [GoatComposerCapsule].
 *
 * Mirrors iOS `attachmentButton` (`ThreadComposerComponents.swift:524-539`): a 20dp plus glyph
 * in `colors.icon` with no fill or border, framed by the minimum touch target and labelled
 * "Add attachment". Android deviation: 48dp target (iOS 44pt) with a circular platform ripple.
 */
@Composable
fun GoatComposerAttachButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    contentDescription: String = "Add attachment",
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .size(GoatLayout.MinTouchTarget)
            .clip(CircleShape)
            .semantics { this.contentDescription = contentDescription }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = Icons.Rounded.Add,
            contentDescription = null,
            tint = if (enabled) colors.icon else colors.iconMuted,
            modifier = Modifier.size(AttachIconSize),
        )
    }
}

/**
 * The other ways to send while a run is active. A long press on [GoatComposerSendButton] opens [items] as a menu (RN
 * SendActionButton.tsx); a tap keeps the default.
 */
@Immutable
data class GoatComposerSendChoice(val label: String, val items: List<GoatMenuItem>)

/** Set by a composer whose run takes a follow-up in more than one way, for the send button inside its capsule. */
val LocalGoatComposerSendChoice = compositionLocalOf<GoatComposerSendChoice?> { null }

/**
 * Monochrome circular Send / Stop primary action button for [GoatComposerCapsule].
 *
 * Mirrors `trailingActionButton` (`ThreadComposerComponents.swift:556-623`) and
 * `ComposerCapsuleStyle` (`ThreadComposerComponents.swift:156-158`, `:193-200`):
 * - 32dp circular fill (`GoatLayout.ComposerActionCircle`, `:156`).
 * - Idle: opaque `colors.primary` fill when [canSend] else opaque `colors.iconMuted` (never
 *   alpha-faded, preserving >= 3:1 disabled contrast, `:193-196`, `:204-211`) with an upward arrow
 *   in `colors.onPrimary` (`:607-611`).
 * - Stop shows only while [isRunning] with nothing to send (`:556`); a sendable draft sends even
 *   while a run streams.
 * - Stop: `colors.primary` fill (or `colors.iconMuted` while [stopPending] disables taps,
 *   `:564-566`, `:588`) with an 11dp rounded (2.5dp) `colors.onPrimary` stop square (`:157-158`,
 *   `:571-579`).
 *
 * Android deviation: expands the touch target to Android's 48dp minimum
 * (`GoatLayout.MinTouchTarget`, iOS uses 44pt at `GoatTokens.swift:208`), uses platform ripple
 * press feedback instead of SwiftUI `OpaqueComposerActionButtonStyle` opacity, and exposes
 * TalkBack `Role.Button` with [sendContentDescription] / [stopContentDescription] on the clickable
 * node.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun GoatComposerSendButton(
    canSend: Boolean,
    isRunning: Boolean,
    onSend: () -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
    sendContentDescription: String = "Send message",
    stopContentDescription: String = "Stop run",
    stopPending: Boolean = false,
    sendIcon: ImageVector = Icons.Rounded.ArrowUpward,
    sendChoice: GoatComposerSendChoice? = LocalGoatComposerSendChoice.current,
) {
    val colors = GoatTheme.colors
    // A sendable draft always sends, even while a run streams; Stop shows only when there is
    // nothing to send (ThreadComposerComponents.swift:556).
    val showsStop = isRunning && !canSend
    val enabled = if (showsStop) !stopPending else canSend
    val description = if (showsStop) stopContentDescription else sendContentDescription
    val fill = when {
        showsStop -> if (stopPending) colors.iconMuted else colors.primary
        canSend -> colors.primary
        else -> colors.iconMuted
    }
    val choice = sendChoice.takeIf { isRunning && canSend }
    // Starts closed again after the choice goes away, so a menu left open by an ending run does not come back.
    var choosing by remember(choice != null) { mutableStateOf(false) }

    Box(
        modifier = modifier
            .sizeIn(
                minWidth = GoatLayout.MinTouchTarget,
                minHeight = GoatLayout.MinTouchTarget,
            )
            .clip(CircleShape)
            .semantics { contentDescription = description }
            .combinedClickable(
                enabled = enabled,
                role = Role.Button,
                onClickLabel = description,
                onLongClickLabel = choice?.label,
                onLongClick = choice?.let { { choosing = true } },
                onClick = if (showsStop) onStop else onSend,
            ),
        contentAlignment = Alignment.Center,
    ) {
        if (choice != null) {
            GoatMenu(expanded = choosing, onDismissRequest = { choosing = false }, items = choice.items, title = choice.label)
        }
        Box(
            modifier = Modifier
                .size(GoatLayout.ComposerActionCircle)
                .clip(CircleShape)
                .background(fill),
            contentAlignment = Alignment.Center,
        ) {
            if (showsStop) {
                Box(
                    modifier = Modifier
                        .size(GoatLayout.ComposerStopSquare)
                        .clip(RoundedCornerShape(GoatLayout.ComposerStopSquareRadius))
                        .background(colors.onPrimary),
                )
            } else {
                Icon(
                    // An offline machine queues to the outbox: pass Icons.Rounded.MoveToInbox, the
                    // stand-in for iOS tray.and.arrow.down (ThreadComposerComponents.swift:607-621).
                    imageVector = sendIcon,
                    contentDescription = null,
                    tint = colors.onPrimary,
                    modifier = Modifier.size(SendArrowIconSize),
                )
            }
        }
    }
}

/**
 * Plain multiline composer text input for the `field` slot of [GoatComposerCapsule].
 *
 * Mirrors `plainComposerField` (`ThreadComposerComponents.swift:501-522`): `GoatType.Input`
 * (16sp regular, `:510`) in `colors.foreground` (`:511`), cursor tint `colors.focus` (`:512`),
 * placeholder in `colors.iconMuted` (`:505`), 8dp vertical padding (`:513`), default 6-line cap
 * (`:509`), and TalkBack `contentDescription = placeholder` (`:521`).
 *
 * Android deviation: uses Compose Foundation [BasicTextField] on the platform font instead of
 * SwiftUI `TextField(.plain)` and keeps the 8dp vertical padding inside `decorationBox` so the
 * entire padded area focuses the editor on tap, with a 48dp minimum height for the touch target.
 */
/**
 * Extracts pasted image URIs from Android [ClipData] without disturbing plain-text items.
 */
fun extractClipboardImageUris(clipData: ClipData?): List<Uri> {
    if (clipData == null || clipData.itemCount <= 0) return emptyList()
    val description = clipData.description
    val descriptionHasImage = description != null && (0 until description.mimeTypeCount).any { idx ->
        val mime = description.getMimeType(idx).orEmpty()
        mime.startsWith("image/", ignoreCase = true) || mime == "image/*"
    }
    val out = ArrayList<Uri>(clipData.itemCount)
    for (i in 0 until clipData.itemCount) {
        val uri = clipData.getItemAt(i)?.uri ?: continue
        val path = uri.toString().lowercase()
        val looksLikeImage = descriptionHasImage ||
            path.contains("/image") ||
            path.endsWith(".png") ||
            path.endsWith(".jpg") ||
            path.endsWith(".jpeg") ||
            path.endsWith(".webp") ||
            path.endsWith(".gif") ||
            path.endsWith(".heic")
        if (looksLikeImage) out.add(uri)
    }
    return out
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun GoatComposerFieldText(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    maxLines: Int = 6,
    enabled: Boolean = true,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
    onTextLayout: (TextLayoutResult) -> Unit = {},
    externalRevision: Long = 0L,
    resetKey: Any? = null,
    onSelectionChange: ((Int) -> Unit)? = null,
    onPasteImageUris: ((List<Uri>) -> Unit)? = null,
    visualTransformation: VisualTransformation = VisualTransformation.None,
    /** May correct an edit before the field takes it, given the value before and the value after. */
    reviseEdit: (TextFieldValue, TextFieldValue) -> TextFieldValue = { _, next -> next },
) {
    val colors = GoatTheme.colors
    val textColor = if (enabled) colors.foreground else colors.iconMuted
    val textStyle = remember(textColor) { GoatType.Input.copy(color = textColor) }
    val cursorBrush = remember(colors.focus) { SolidColor(colors.focus) }
    val sync = remember(resetKey) {
        ComposerTextFieldSynchronizer(
            initialText = value,
            initialExternalRevision = externalRevision,
        )
    }
    val currentValue: TextFieldValue = sync.previewExternal(
        externalText = value,
        externalRevision = externalRevision,
    )
    SideEffect {
        sync.commitExternal(
            externalText = value,
            externalRevision = externalRevision,
        )
    }

    val receiveModifier = if (onPasteImageUris != null) {
        val listener = remember(onPasteImageUris) {
            ReceiveContentListener { transferableContent: TransferableContent ->
                if (!transferableContent.hasMediaType(MediaType.Image)) {
                    return@ReceiveContentListener transferableContent
                }
                val uris = extractClipboardImageUris(transferableContent.clipEntry.clipData)
                if (uris.isNotEmpty()) {
                    onPasteImageUris(uris)
                    transferableContent.consume { item -> item.uri != null && item.uri in uris }
                } else {
                    transferableContent
                }
            }
        }
        Modifier.contentReceiver(listener)
    } else {
        Modifier
    }

    BasicTextField(
        value = currentValue,
        onValueChange = { typed ->
            val next = reviseEdit(sync.value, typed)
            val prevSelectionEnd = sync.value.selection.end
            val changedText = sync.onLocalChange(next)
            if (changedText != null) onValueChange(changedText)
            if (changedText != null || next.selection.end != prevSelectionEnd) {
                onSelectionChange?.invoke(next.selection.end)
            }
        },
        modifier = modifier
            .then(receiveModifier)
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .semantics { contentDescription = placeholder },
        enabled = enabled,
        textStyle = textStyle,
        maxLines = maxLines.coerceAtLeast(1),
        cursorBrush = cursorBrush,
        visualTransformation = visualTransformation,
        keyboardOptions = keyboardOptions,
        keyboardActions = keyboardActions,
        onTextLayout = onTextLayout,
        decorationBox = { innerTextField ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = ComposerFieldVerticalPadding),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (currentValue.text.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = GoatType.Input,
                        color = colors.iconMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                innerTextField()
            }
        },
    )
}
