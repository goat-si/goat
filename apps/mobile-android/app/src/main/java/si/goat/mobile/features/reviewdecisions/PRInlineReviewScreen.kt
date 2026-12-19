package si.goat.mobile.features.reviewdecisions

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Inline review surface for lane A6 (`ThreadReview` / `ThreadReviewComment`).
 *
 * RN truth:
 * - apps/mobile/src/features/review/useReviewCommentSelectionController.ts:73-138
 * - apps/mobile/src/features/review/ReviewSheet.tsx:203-260,978-983 (sticky range bar + clear)
 * - apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:55-86,148-395
 * - apps/mobile/src/features/review/reviewDiffRendering.tsx:22-40
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun PRInlineReviewScreen(
    viewModel: ReviewAndDecisionsViewModel,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    remember(context) { AppOwnedReviewAttachmentReleaser.registerAppDirectories(context) }
    val state by viewModel.uiState.collectAsState()
    PRInlineReviewContent(
        state = state,
        onLongPressLine = viewModel::longPressLine,
        onTapLine = viewModel::tapLine,
        onRevealFile = viewModel::revealFile,
        onOpenComposer = viewModel::openComposer,
        onClearSelection = viewModel::clearSelection,
        onDismissComposer = viewModel::dismissComposer,
        onCommentChange = viewModel::updateComment,
        onPickImages = viewModel::addPickedCommentImages,
        onPasteImages = viewModel::pasteCommentImages,
        onRemoveAttachment = viewModel::removeCommentAttachment,
        onSubmit = viewModel::submitComment,
        onDismissAlert = viewModel::dismissAlert,
        modifier = modifier,
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun PRInlineReviewContent(
    state: ReviewDecisionsUiState,
    onLongPressLine: (String, Int) -> Unit,
    onTapLine: (String, Int) -> Unit,
    onRevealFile: (String) -> Unit,
    onOpenComposer: () -> Unit,
    onClearSelection: () -> Unit,
    onDismissComposer: () -> Unit,
    onCommentChange: (String) -> Unit,
    onPickImages: (List<ReviewCommentImageAttachment>) -> Unit,
    onPasteImages: (List<ReviewCommentImageAttachment>) -> Unit,
    onRemoveAttachment: (String) -> Unit,
    onSubmit: () -> Unit,
    onDismissAlert: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val hasRangeTarget = state.target != null && state.target.startIndex != state.target.endIndex
    val showRangeBar = hasRangeTarget || state.pendingRange != null
    Box(modifier = modifier.fillMaxSize().background(colors.screen)) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 16.dp)
                .padding(bottom = if (showRangeBar) 76.dp else 0.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            state.files.forEach { file ->
                Text(file.path, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                when (val preview = ReviewPreviewPolicy.previewState(file, revealed = file.id in state.revealedFileIds)) {
                    ReviewFilePreview.Render -> Column {
                        var lineIndex = 0
                        file.rows.forEachIndexed { rowIndex, row ->
                            when (row) {
                                is ReviewRow.Hunk -> {
                                    if (rowIndex > 0) Spacer(Modifier.height(12.dp))
                                    HunkHeader(row)
                                }
                                is ReviewRow.Line -> {
                                    val index = lineIndex++
                                    ReviewLineRow(
                                        file = file,
                                        line = row.line,
                                        lineIndex = index,
                                        selected = isLineSelected(state, file.path, index),
                                        onClick = { onTapLine(file.path, index) },
                                        onLongClick = { onLongPressLine(file.path, index) },
                                    )
                                }
                            }
                        }
                    }
                    is ReviewFilePreview.Suppressed -> SuppressedNotice(preview, onLoad = { onRevealFile(file.id) })
                }
            }
        }
        if (showRangeBar) {
            StickyRangeActionBar(
                state = state,
                onOpenComposer = onOpenComposer,
                onClearSelection = onClearSelection,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .padding(horizontal = 18.dp, vertical = 18.dp),
            )
        }
    }
    if (state.composerOpen) {
        CommentSheet(
            state = state,
            onDismiss = onDismissComposer,
            onCommentChange = onCommentChange,
            onPickImages = onPickImages,
            onPasteImages = onPasteImages,
            onRemoveAttachment = onRemoveAttachment,
            onSubmit = onSubmit,
        )
    }
    val alert = state.alert
    if (alert != null) {
        AlertDialog(
            onDismissRequest = onDismissAlert,
            confirmButton = {
                TextButton(onClick = onDismissAlert, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("OK", fontSize = 14.sp, color = colors.foreground)
                }
            },
            title = { Text(alert.title, fontSize = 18.sp, color = colors.foreground) },
            text = { Text(alert.message, fontSize = 14.sp, color = colors.foreground) },
            containerColor = colors.card,
        )
    }
}

@Composable
private fun HunkHeader(row: ReviewRow.Hunk) {
    val colors = GoatTheme.colors
    val label = if (row.context.isNullOrBlank()) row.header else "${row.header} ${row.context}"
    Text(
        text = label,
        color = colors.diffHunkForeground,
        style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
        modifier = Modifier.fillMaxWidth().background(colors.diffHunkSurface).padding(horizontal = 8.dp, vertical = 8.dp),
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ReviewLineRow(
    file: ReviewFile,
    line: ReviewLine,
    lineIndex: Int,
    selected: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val number = ReviewCommentFormat.unifiedLineNumber(line)
    val marker = when (line.change) {
        ReviewChange.ADD -> "+"
        ReviewChange.DELETE -> "-"
        ReviewChange.CONTEXT -> " "
    }
    val ink = when (line.change) {
        ReviewChange.ADD -> colors.diffAddForeground
        ReviewChange.DELETE -> colors.diffRemoveForeground
        ReviewChange.CONTEXT -> colors.foreground
    }
    val rowSurface = when (line.change) {
        ReviewChange.ADD -> colors.diffAddSurface
        ReviewChange.DELETE -> colors.diffRemoveSurface
        ReviewChange.CONTEXT -> colors.screen
    }
    val wordHighlight = when (line.change) {
        ReviewChange.ADD -> colors.diffAddForeground.copy(alpha = 0.28f)
        ReviewChange.DELETE -> colors.diffRemoveForeground.copy(alpha = 0.28f)
        ReviewChange.CONTEXT -> colors.foreground.copy(alpha = 0.28f)
    }
    val ranges = remember(file, line) { wordRangesForLine(file.lines, line) }
    val content = buildAnnotatedString {
        if (ranges.isEmpty()) {
            append(line.content)
        } else {
            var cursor = 0
            for (range in ranges) {
                val start = range.first.coerceIn(0, line.content.length)
                val end = (range.last + 1).coerceIn(start, line.content.length)
                if (start > cursor) append(line.content.substring(cursor, start))
                if (end > start) {
                    withStyle(SpanStyle(color = ink, background = wordHighlight, textDecoration = TextDecoration.None)) {
                        append(line.content.substring(start, end))
                    }
                }
                cursor = end
            }
            if (cursor < line.content.length) append(line.content.substring(cursor))
        }
    }
    val description = if (number != null) "Line $number" else "Line ${lineIndex + 1}"
    val interaction = remember { MutableInteractionSource() }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .background(rowSurface)
            .drawBehind {
                if (!selected) return@drawBehind
                drawRect(
                    color = colors.foreground,
                    size = Size(4.dp.toPx(), size.height),
                )
            }
            .combinedClickable(
                interactionSource = interaction,
                indication = ripple(),
                onClick = onClick,
                onLongClick = onLongClick,
            )
            .semantics { contentDescription = description },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = number?.toString() ?: "",
            color = colors.foregroundMuted,
            style = GoatTokens.MonoStyle,
            modifier = Modifier.width(48.dp).padding(start = 8.dp),
        )
        Text(marker, color = ink, style = GoatTokens.MonoStyle)
        Text(
            text = content,
            color = ink,
            style = GoatTokens.MonoStyle,
            maxLines = 1,
            modifier = Modifier.horizontalScroll(rememberScrollState()).padding(end = 8.dp),
        )
    }
}

@Composable
private fun SuppressedNotice(preview: ReviewFilePreview.Suppressed, onLoad: () -> Unit) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(preview.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        Text(preview.message, fontSize = 14.sp, color = colors.foregroundMuted)
        val action = preview.actionLabel
        if (action != null) {
            Button(
                onClick = onLoad,
                modifier = Modifier.heightIn(min = 48.dp),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            ) {
                Text(action, fontSize = 14.sp)
            }
        }
    }
}

/**
 * Sticky bottom range selection bar matching RN `ReviewSelectionActionBar`
 * (apps/mobile/src/features/review/ReviewSheet.tsx:203-260,978-983).
 */
@Composable
private fun StickyRangeActionBar(
    state: ReviewDecisionsUiState,
    onOpenComposer: () -> Unit,
    onClearSelection: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val target = state.target
    val hasRange = target != null && target.startIndex != target.endIndex
    Row(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (hasRange && target != null) {
            val label = "Comment on ${ReviewCommentFormat.rangeLabel(target)}"
            Button(
                onClick = onOpenComposer,
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 48.dp)
                    .semantics { contentDescription = label },
                shape = RoundedCornerShape(24.dp),
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            ) {
                Icon(
                    imageVector = Icons.Outlined.ChatBubbleOutline,
                    contentDescription = null,
                    tint = colors.onPrimary,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text(label, fontSize = 15.sp, maxLines = 1)
            }
        } else {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 48.dp)
                    .background(colors.primary, RoundedCornerShape(24.dp))
                    .padding(horizontal = 20.dp)
                    .semantics { contentDescription = "Select range end" },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.FilterList,
                    contentDescription = null,
                    tint = colors.onPrimary,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text("Select range end", fontSize = 15.sp, color = colors.onPrimary, maxLines = 1)
            }
        }
        IconButton(
            onClick = onClearSelection,
            modifier = Modifier
                .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                .background(colors.primary, CircleShape)
                .semantics { contentDescription = "Cancel" },
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "Cancel",
                tint = colors.onPrimary,
            )
        }
    }
}

private fun isLineSelected(state: ReviewDecisionsUiState, filePath: String, index: Int): Boolean {
    val target = state.target
    if (target != null && target.filePath == filePath) {
        val start = minOf(target.startIndex, target.endIndex)
        val end = maxOf(target.startIndex, target.endIndex)
        if (start != end && index in start..end) return true
        if (start == end && index == start && state.pendingRange == null) return true
    }
    val pending = state.pendingRange ?: return false
    return pending.filePath == filePath && pending.lineIndex == index && (target == null || target.startIndex == target.endIndex)
}
