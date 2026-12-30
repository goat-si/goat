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
private val ExpandedFieldTopPaddingWithAccessory = 6.dp
private val ExpandedFieldTopPaddingDefault = 10.dp

private val CompactMinEditorWidth = 80.dp

private val RailGap = 8.dp

private val NarrowRailWidth = 120.dp
private val ExpandedMinEditorHeight = 36.dp
private val ExpandedFieldBottomGap = 4.dp
private val ComposerFieldVerticalPadding = 8.dp
private val SendArrowIconSize = 18.dp

private val AttachIconSize = 20.dp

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

        val accessoryMaxHeight = if (boundedHeight) {
            (constraints.maxHeight - railHeight - topPad - gap - editorFloor).coerceAtLeast(0)
        } else {
            Constraints.Infinity
        }
        val accessoryP = measurables[4].measure(
            loose.copy(minWidth = fullWidth, maxHeight = accessoryMaxHeight),
        )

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

@Immutable
data class GoatComposerSendChoice(val label: String, val items: List<GoatMenuItem>)

val LocalGoatComposerSendChoice = compositionLocalOf<GoatComposerSendChoice?> { null }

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
    val showsStop = isRunning && !canSend
    val enabled = if (showsStop) !stopPending else canSend
    val description = if (showsStop) stopContentDescription else sendContentDescription
    val fill = when {
        showsStop -> if (stopPending) colors.iconMuted else colors.primary
        canSend -> colors.primary
        else -> colors.iconMuted
    }
    val choice = sendChoice.takeIf { isRunning && canSend }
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
                    imageVector = sendIcon,
                    contentDescription = null,
                    tint = colors.onPrimary,
                    modifier = Modifier.size(SendArrowIconSize),
                )
            }
        }
    }
}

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
