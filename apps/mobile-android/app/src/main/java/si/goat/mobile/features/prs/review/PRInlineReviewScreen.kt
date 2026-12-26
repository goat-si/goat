package si.goat.mobile.features.prs.review

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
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
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Inline review. ReviewCommentComposerSheet.tsx:148-388 and useReviewCommentSelectionController.ts:69-132.
 * Line numbers follow getReviewUnifiedLineNumber (reviewCommentSelection.ts:181-183):
 * newLineNumber ?: oldLineNumber. Add Comment is a Material 3 sheet; system back dismisses it.
 * Contiguous rows follow apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:55-86.
 * Add and delete rows use the diff surfaces (reviewDiffRendering.tsx:22-26). Word-diff ranges stay
 * on top of that tint (reviewDiffRendering.tsx:35-40, highlightReviewSelectedLines.ts:68-80).
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun PRInlineReviewScreen(
    viewModel: ReviewAndDecisionsViewModel,
    modifier: Modifier = Modifier,
    onRefresh: (() -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    PRInlineReviewContent(
        state = state,
        onLongPressLine = viewModel::longPressLine,
        onTapLine = viewModel::tapLine,
        onRevealFile = viewModel::revealFile,
        onOpenComposer = viewModel::openComposer,
        onDismissComposer = viewModel::dismissComposer,
        onCommentChange = viewModel::updateComment,
        onSubmit = viewModel::submitComment,
        onDismissAlert = viewModel::dismissAlert,
        onRefresh = onRefresh ?: viewModel::refreshReview,
        modifier = modifier,
    )
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun PRInlineReviewContent(
    state: ReviewDecisionsUiState,
    onLongPressLine: (String, Int) -> Unit,
    onTapLine: (String, Int) -> Unit,
    onRevealFile: (String) -> Unit,
    onOpenComposer: () -> Unit,
    onDismissComposer: () -> Unit,
    onCommentChange: (String) -> Unit,
    onSubmit: () -> Unit,
    onDismissAlert: () -> Unit,
    modifier: Modifier = Modifier,
    onRefresh: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    PullToRefreshBox(
        isRefreshing = state.isRefreshing,
        onRefresh = { onRefresh?.invoke() },
        modifier = modifier.fillMaxSize().background(colors.screen),
    ) {
        Column(
            modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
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
            RangeAction(state, onOpenComposer)
        }
    }
    if (state.composerOpen) {
        CommentSheet(state, onDismissComposer, onCommentChange, onSubmit)
    }
    val alert = state.alert
    if (alert != null) {
        AlertDialog(
            onDismissRequest = onDismissAlert,
            confirmButton = {
                TextButton(onClick = onDismissAlert, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text(stringResource(R.string.action_ok), fontSize = 14.sp, color = colors.foreground)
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
    val tr = appCopy()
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
    val ranges = remember(file, line) { wordRanges(file, line) }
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
    val description = if (number != null) tr("Line $number") else tr("Line ${lineIndex + 1}")
    val interaction = remember { MutableInteractionSource() }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .background(rowSurface)
            .drawBehind {
                if (!selected) return@drawBehind
                // Marker sits on the tint. A full gray fill was hiding the add and delete surfaces.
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
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(tr(preview.title), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        Text(tr.message(preview.message), fontSize = 14.sp, color = colors.foregroundMuted)
        val action = preview.actionLabel
        if (action != null) {
            Button(
                onClick = onLoad,
                modifier = Modifier.heightIn(min = 48.dp),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            ) {
                Text(tr(action), fontSize = 14.sp)
            }
        }
    }
}

@Composable
private fun RangeAction(state: ReviewDecisionsUiState, onOpenComposer: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val target = state.target
    if (target != null && target.startIndex != target.endIndex) {
        val label = tr("Comment on ${ReviewCommentFormat.rangeLabel(target)}")
        Button(
            onClick = onOpenComposer,
            modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label },
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
        ) {
            Text(label, fontSize = 14.sp)
        }
    } else if (state.pendingRange != null) {
        val selectRangeEnd = stringResource(R.string.review_inline_select_range_end)
        Text(
            text = selectRangeEnd,
            fontSize = 14.sp,
            color = colors.foregroundMuted,
            modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = selectRangeEnd },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CommentSheet(
    state: ReviewDecisionsUiState,
    onDismiss: () -> Unit,
    onCommentChange: (String) -> Unit,
    onSubmit: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val form = rememberGoatFormSheet(isDirty = state.commentDraft.isNotBlank(), skipPartiallyExpanded = false, onClose = onDismiss)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = form.state,
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { GoatSheetGrabber() },
        properties = form.properties,
    ) {
        GoatFormSheetBack(form)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.MinTouchTarget),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val closeLabel = stringResource(R.string.review_inline_close)
                Box(
                    modifier = Modifier
                        .size(GoatLayout.MinTouchTarget)
                        .clip(CircleShape)
                        .clickable(role = Role.Button, onClick = form.close)
                        .semantics { contentDescription = closeLabel },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .size(40.dp)
                            .clip(CircleShape)
                            .background(colors.groupedCard),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
                Text(
                    text = stringResource(R.string.review_inline_add_comment),
                    style = GoatType.HeaderTitle,
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                    modifier = Modifier
                        .weight(1f)
                        .semantics { heading() },
                )
                Spacer(modifier = Modifier.size(GoatLayout.MinTouchTarget))
            }

            val target = state.target
            if (target == null) {
                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 20.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.review_inline_no_selection),
                            style = MaterialTheme.typography.titleMedium.copy(
                                fontSize = 16.sp,
                                fontWeight = FontWeight.SemiBold,
                            ),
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
                val selectedLines = remember(target) {
                    val start = minOf(target.startIndex, target.endIndex).coerceAtLeast(0)
                    val end = maxOf(target.startIndex, target.endIndex).coerceAtMost(target.lines.lastIndex)
                    if (target.lines.isEmpty() || start > end) emptyList() else target.lines.subList(start, end + 1)
                }

                Column(
                    modifier = Modifier.padding(horizontal = 4.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = tr(ReviewCommentFormat.selectionLabel(target)).uppercase(),
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = target.filePath,
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (selectedLines.isNotEmpty()) {
                    Surface(
                        shape = RoundedCornerShape(22.dp),
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            selectedLines.take(5).forEach { line ->
                                val bg = when (line.change) {
                                    ReviewChange.ADD -> colors.diffAddSurface
                                    ReviewChange.DELETE -> colors.diffRemoveSurface
                                    ReviewChange.CONTEXT -> colors.card
                                }
                                val fg = when (line.change) {
                                    ReviewChange.ADD -> colors.diffAddForeground
                                    ReviewChange.DELETE -> colors.diffRemoveForeground
                                    ReviewChange.CONTEXT -> colors.foreground
                                }
                                val prefix = when (line.change) {
                                    ReviewChange.ADD -> "+"
                                    ReviewChange.DELETE -> "-"
                                    ReviewChange.CONTEXT -> " "
                                }
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .background(bg)
                                        .padding(horizontal = 12.dp, vertical = 6.dp),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = ReviewCommentFormat.unifiedLineNumber(line)?.toString().orEmpty(),
                                        style = GoatTokens.MonoStyle,
                                        color = colors.foregroundMuted,
                                        textAlign = TextAlign.End,
                                        modifier = Modifier.width(34.dp),
                                    )
                                    Text(
                                        text = "$prefix${line.content}",
                                        style = GoatTokens.MonoStyle,
                                        color = fg,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }

                val commentLabel = stringResource(R.string.review_inline_comment)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = commentLabel,
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    OutlinedTextField(
                        value = state.commentDraft,
                        onValueChange = onCommentChange,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 132.dp),
                        shape = RoundedCornerShape(20.dp),
                        placeholder = { Text(stringResource(R.string.review_inline_comment_placeholder), fontSize = 16.sp, color = colors.foregroundMuted) },
                        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedBorderColor = colors.focus,
                            unfocusedBorderColor = colors.border,
                            focusedContainerColor = colors.card,
                            unfocusedContainerColor = colors.card,
                            focusedTextColor = colors.foreground,
                            unfocusedTextColor = colors.foreground,
                        ),
                    )
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                ) {
                    Button(
                        onClick = onSubmit,
                        enabled = state.canSubmitComment,
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = commentLabel },
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                            disabledContainerColor = colors.secondarySurface,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                    ) {
                        Text(commentLabel, fontSize = 14.sp)
                    }
                }
            }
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

private fun wordRanges(file: ReviewFile, line: ReviewLine): List<IntRange> {
    val pairIndex = line.comparisonIndex ?: return emptyList()
    val pair = file.lines.getOrNull(pairIndex) ?: return emptyList()
    return when (line.change) {
        ReviewChange.DELETE -> ReviewWordDiff.ranges(line.content, pair.content).first
        ReviewChange.ADD -> ReviewWordDiff.ranges(pair.content, line.content).second
        ReviewChange.CONTEXT -> emptyList()
    }
}
