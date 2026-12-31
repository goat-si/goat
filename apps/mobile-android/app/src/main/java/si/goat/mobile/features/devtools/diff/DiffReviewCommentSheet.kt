package si.goat.mobile.features.devtools.diff

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.material3.OutlinedIconButton
import androidx.compose.material.icons.rounded.Add
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind

private const val COMMENT_PREVIEW_LINES = 5
private val COMMENT_PREVIEW_MAX_HEIGHT = 26.dp * COMMENT_PREVIEW_LINES

/** Selected diff line context for [ReviewAddCommentModalSheet]. */
data class DiffLineCommentTarget(
    val filePath: String,
    val line: DiffLineItem,
    /** Every commented line, first to last; [line] is the first. */
    val lines: List<DiffLineItem> = listOf(line),
    /** Position of [line] in its file's diff (RN `ReviewCommentTarget.startIndex`). */
    val startIndex: Int? = null,
) {
    val unifiedLineNumber: Int? get() = line.newLine ?: line.oldLine

    private val orderedRange: Pair<Int, Int>?
        get() {
            val first = unifiedLineNumber ?: return null
            val last = lines.last().let { it.newLine ?: it.oldLine } ?: return null
            return if (first <= last) first to last else null
        }

    /** RN `selectionLabel` (ReviewCommentComposerSheet.tsx:146-153). */
    val selectionLabel: String
        get() {
            val range = orderedRange
            return when {
                lines.size == 1 -> unifiedLineNumber?.let { "LINE $it" } ?: "FILE COMMENT"
                range != null && range.first < range.second -> "LINES ${range.first}-${range.second}"
                else -> "${lines.size} LINES SELECTED"
            }
        }

    /** RN `formatReviewSelectedRangeLabel` (reviewCommentSelection.ts:210-235), for example "+2 to +3". */
    val rangeLabel: String
        get() {
            val (first, last) = orderedRange ?: return if (lines.size == 1) "file" else "${lines.size} lines"
            val sign = diffLinePrefix(line.kind).takeIf { line.kind != DiffLineKind.CONTEXT && lines.all { it.kind == line.kind } }.orEmpty()
            return if (first == last) "$sign$first" else "$sign$first to $sign$last"
        }
}

/**
 * RN `ReviewCommentComposerSheet` (`ThreadReviewComment--default.png`) 1:1 sheet body, usable
 * inside [ReviewAddCommentModalSheet] or hosted directly by the `ThreadReviewComment` route.
 */
@Composable
fun ReviewAddCommentSheetBody(
    target: DiffLineCommentTarget?,
    commentText: String,
    onCommentTextChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
    modifier: Modifier = Modifier,
    showGrabber: Boolean = false,
    filePathFallback: String? = null,
    scopeTitleFallback: String? = null,
    allowGeneralComment: Boolean = false,
    attachments: List<ReviewCommentImageAttachment> = emptyList(),
    attachmentError: String? = null,
    isAddingImage: Boolean = false,
    onPasteImageFromClipboard: (() -> Unit)? = null,
    onAddImage: (() -> Unit)? = null,
    onRemoveAttachment: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val closeLabel = stringResource(R.string.fleet_close)
    val addCommentLabel = stringResource(R.string.review_inline_add_comment)
    val commentLabel = stringResource(R.string.review_inline_comment)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.sheet)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp)
            .padding(bottom = 28.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (showGrabber) GoatSheetGrabber()
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = closeLabel },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier.size(40.dp).clip(CircleShape).background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.icon, modifier = Modifier.size(18.dp))
                }
            }
            Text(
                text = addCommentLabel,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            Spacer(modifier = Modifier.size(GoatLayout.MinTouchTarget))
        }

        if (target == null && !allowGeneralComment) {
            Surface(
                shape = RoundedCornerShape(22.dp),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = stringResource(R.string.review_inline_no_selection),
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    Text(
                        text = stringResource(R.string.review_inline_select_line_first),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
        } else {
            Column(modifier = Modifier.padding(horizontal = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = target?.selectionLabel
                            ?: if (!filePathFallback.isNullOrBlank()) "FILE COMMENT" else "REVIEW COMMENT",
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                        color = colors.foregroundMuted,
                    )
                    if (target != null && target.lines.size > 1) {
                        Text(
                            text = "${target.lines.size} lines selected",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                Text(
                    text = target?.filePath
                        ?: filePathFallback?.takeIf { it.isNotBlank() }
                        ?: scopeTitleFallback?.takeIf { it.isNotBlank() }
                        ?: "Review",
                    style = GoatTokens.MonoStyle,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (target != null) {
                CommentedLines(target)
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = commentLabel,
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    if (onPasteImageFromClipboard != null) {
                        OutlinedButton(
                            onClick = onPasteImageFromClipboard,
                            shape = CircleShape,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.ContentPaste,
                                contentDescription = null,
                                tint = colors.icon,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(modifier = Modifier.width(6.dp))
                            Text(
                                text = "Paste image",
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foreground,
                            )
                        }
                    }
                }
                OutlinedTextField(
                    value = commentText,
                    onValueChange = onCommentTextChange,
                    placeholder = {
                        Text("Leave a comment...", style = MaterialTheme.typography.bodyLarge, color = colors.foregroundTertiary)
                    },
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                    shape = RoundedCornerShape(20.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 128.dp),
                )
                if (attachments.isNotEmpty()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (att in attachments) {
                            Surface(
                                shape = RoundedCornerShape(14.dp),
                                color = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            ) {
                                Row(
                                    modifier = Modifier.padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Rounded.Image,
                                        contentDescription = null,
                                        tint = colors.icon,
                                        modifier = Modifier.size(16.dp),
                                    )
                                    Column {
                                        Text(
                                            text = att.filename,
                                            style = MaterialTheme.typography.labelMedium,
                                            color = colors.foreground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        Text(
                                            text = att.sizeLabel,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                    if (onRemoveAttachment != null) {
                                        IconButton(
                                            onClick = { onRemoveAttachment(att.id) },
                                            modifier = Modifier.size(GoatTokens.MinTouchTarget),
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.Close,
                                                contentDescription = "Remove ${att.filename}",
                                                tint = colors.foregroundMuted,
                                                modifier = Modifier.size(16.dp),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if (isAddingImage) {
                    Text(
                        text = "Adding image...",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 4.dp).semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                if (!attachmentError.isNullOrBlank()) {
                    Text(
                        text = attachmentError,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                        modifier = Modifier.padding(horizontal = 4.dp),
                    )
                }
            }
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                if (onAddImage != null) {
                    OutlinedIconButton(
                        onClick = onAddImage,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(Icons.Rounded.Add, contentDescription = "Add image", tint = colors.icon, modifier = Modifier.size(20.dp))
                    }
                }
                Spacer(modifier = Modifier.weight(1f))
                val canSubmit = !isAddingImage && (commentText.isNotBlank() || attachments.isNotEmpty())
                Button(
                    onClick = { if (canSubmit) onSubmit() },
                    enabled = canSubmit,
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.secondarySurface,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = commentLabel },
                ) {
                    Text(commentLabel, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

/** The commented lines as the diff draws them, scrolling past [COMMENT_PREVIEW_LINES] (RN REVIEW_COMMENT_PREVIEW_MAX_LINES). */
@Composable
private fun CommentedLines(target: DiffLineCommentTarget) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(22.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        LazyColumn(modifier = Modifier.fillMaxWidth().heightIn(max = COMMENT_PREVIEW_MAX_HEIGHT)) {
            items(target.lines) { line ->
                val (background, foreground) = when (line.kind) {
                    DiffLineKind.ADDITION -> colors.diffAddSurface to colors.diffAddForeground
                    DiffLineKind.DELETION -> colors.diffRemoveSurface to colors.diffRemoveForeground
                    else -> colors.card to colors.foreground
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(background)
                        .padding(horizontal = 12.dp, vertical = if (target.lines.size == 1) 10.dp else 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = (line.newLine ?: line.oldLine)?.toString().orEmpty(),
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.End,
                        modifier = Modifier.width(34.dp),
                    )
                    Text(
                        text = "${diffLinePrefix(line.kind)}${line.content}",
                        style = GoatTokens.MonoStyle,
                        color = foreground,
                        maxLines = if (target.lines.size == 1) 3 else 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}

/** Modal bottom sheet wrapper around [ReviewAddCommentSheetBody] for inline presentation from [DiffViewerScreen]. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewAddCommentModalSheet(
    target: DiffLineCommentTarget?,
    commentText: String,
    onCommentTextChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
    filePathFallback: String? = null,
    scopeTitleFallback: String? = null,
    allowGeneralComment: Boolean = true,
    attachments: List<ReviewCommentImageAttachment> = emptyList(),
    attachmentError: String? = null,
    isAddingImage: Boolean = false,
    onPasteImageFromClipboard: (() -> Unit)? = null,
    onAddImage: (() -> Unit)? = null,
    onRemoveAttachment: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    // Half open, the sheet would hide its own buttons.
    val form = rememberGoatFormSheet(isDirty = commentText.isNotBlank() || attachments.isNotEmpty(), onClose = onDismiss)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = form.state,
        properties = form.properties,
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { GoatSheetGrabber() },
    ) {
        GoatFormSheetBack(form)
        ReviewAddCommentSheetBody(
            target = target,
            commentText = commentText,
            onCommentTextChange = onCommentTextChange,
            onDismiss = form.close,
            onSubmit = onSubmit,
            showGrabber = false,
            filePathFallback = filePathFallback,
            scopeTitleFallback = scopeTitleFallback,
            allowGeneralComment = allowGeneralComment,
            attachments = attachments,
            attachmentError = attachmentError,
            isAddingImage = isAddingImage,
            onPasteImageFromClipboard = onPasteImageFromClipboard,
            onAddImage = onAddImage,
            onRemoveAttachment = onRemoveAttachment,
        )
    }
}
