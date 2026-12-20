package si.goat.mobile.features.devtools.diff

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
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
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.sheet

/**
 * Recessed concentric segmented selector for diff scopes (PHIL-03 / PHIL-05 / INV-05).
 */
@Composable
fun DiffScopeSegmentedBar(
    selectedScope: DiffScope,
    onSelectScope: (DiffScope) -> Unit,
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
    ) {
        for (option in DiffScope.entries) {
            val isSelected = option == selectedScope
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(9.dp))
                    .background(if (isSelected) colors.primary else Color.Transparent)
                    .semantics { this.selected = isSelected }
                    .clickable(role = Role.Tab, onClick = { onSelectScope(option) })
                    .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = option.label,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (isSelected) colors.onPrimary else colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/**
 * Fixed-width monochrome dropdown menu for the secondary review-state filter (PHIL-04 invariant
 * width so switching All/Unreviewed/Reviewed never resizes the adjacent search field; PHIL-05).
 */
@Composable
fun DiffReviewFilterDropdown(
    selectedFilter: DiffReviewFilter,
    onSelectFilter: (DiffReviewFilter) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }

    Box(modifier = modifier) {
        Surface(
            onClick = { expanded = true },
            shape = RoundedCornerShape(10.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .width(126.dp)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { stateDescription = selectedFilter.label },
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 12.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = selectedFilter.label,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Icon(
                    imageVector = Icons.Rounded.ArrowDropDown,
                    contentDescription = "Choose review filter",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            containerColor = colors.card,
        ) {
            for (option in DiffReviewFilter.entries) {
                val isCurrent = option == selectedFilter
                DropdownMenuItem(
                    text = {
                        Text(
                            text = if (isCurrent) "${option.label}  ✓" else option.label,
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                            fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Normal,
                        )
                    },
                    onClick = {
                        expanded = false
                        onSelectFilter(option)
                    },
                )
            }
        }
    }
}

/**
 * Flat borderless changed-file row inside one unified container (PHIL-01 single selection mark,
 * PHIL-03 monochrome controls, >= 12sp typography floor).
 */
@Composable
fun DiffFileRowCard(
    file: DiffFileSummaryItem,
    selected: Boolean,
    isFirst: Boolean,
    isLast: Boolean,
    onSelect: () -> Unit,
    onToggleReviewed: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val statusFg = when (file.status) {
        DiffFileStatus.ADDED -> colors.diffAddForeground
        DiffFileStatus.DELETED -> colors.diffRemoveForeground
        DiffFileStatus.MODIFIED, DiffFileStatus.RENAMED, DiffFileStatus.BINARY -> colors.foregroundMuted
    }
    val statusBg = when (file.status) {
        DiffFileStatus.ADDED -> colors.diffAddSurface
        DiffFileStatus.DELETED -> colors.diffRemoveSurface
        DiffFileStatus.MODIFIED, DiffFileStatus.RENAMED, DiffFileStatus.BINARY -> colors.groupedCard
    }
    val rowShape = groupedRowShape(isFirst = isFirst, isLast = isLast, radius = GoatTokens.CardRadius)
    val rowBg = if (selected) colors.groupedCard else colors.card

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(rowShape)
            .background(rowBg)
            .drawGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = isFirst,
                drawBottom = isLast,
                radius = GoatTokens.CardRadius,
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { this.selected = selected }
                .clickable(role = Role.Tab, onClick = onSelect)
                .padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(24.dp)
                    .background(statusBg, RoundedCornerShape(6.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = file.status.shortCode,
                    style = MaterialTheme.typography.labelMedium,
                    color = statusFg,
                )
            }

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = file.path.substringAfterLast('/'),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = file.path,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (file.isBinary) {
                Text(
                    text = "BIN",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        text = "+${file.additions}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.diffAddForeground,
                    )
                    Text(
                        text = "-${file.deletions}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.diffRemoveForeground,
                    )
                }
            }

            IconButton(
                onClick = onToggleReviewed,
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics {
                        stateDescription = if (file.reviewed) "Reviewed" else "Unreviewed"
                    },
            ) {
                Icon(
                    imageVector = if (file.reviewed) Icons.Rounded.CheckCircle else Icons.Rounded.RadioButtonUnchecked,
                    contentDescription = if (file.reviewed) "Mark ${file.path} unreviewed" else "Mark ${file.path} reviewed",
                    tint = if (file.reviewed) colors.foreground else colors.foregroundTertiary,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        if (!isLast) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        }
    }
}

@Composable
fun DiffHunkHeaderRow(
    hunk: DiffHunkItem,
    collapsed: Boolean,
    hasBody: Boolean,
    onToggleCollapse: () -> Unit,
    onCopyHunk: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = groupedRowShape(isFirst = true, isLast = !hasBody, radius = GoatTokens.CardRadius)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 10.dp)
            .clip(shape)
            .background(colors.diffHunkSurface)
            .drawGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = true,
                drawBottom = !hasBody,
                radius = GoatTokens.CardRadius,
            )
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics {
                stateDescription = if (collapsed) "Collapsed" else "Expanded"
            }
            .clickable(onClick = onToggleCollapse)
            .padding(start = 10.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = if (collapsed) Icons.Rounded.KeyboardArrowRight else Icons.Rounded.KeyboardArrowDown,
            contentDescription = null,
            tint = colors.diffHunkForeground,
            modifier = Modifier.size(18.dp),
        )
        Text(
            text = hunk.header,
            style = GoatTokens.MonoStyle,
            color = colors.diffHunkForeground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        IconButton(
            onClick = onCopyHunk,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Rounded.ContentCopy,
                contentDescription = "Copy hunk ${hunk.oldStart} to ${hunk.newStart}",
                tint = colors.foregroundMuted,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

/**
 * Virtualized single diff line item rendered directly inside [LazyColumn], sharing a synchronized
 * [horizontalScrollState] and uniform [sharedRowWidth] so `+`/`-` background tints span edge-to-edge.
 */
@Composable
fun DiffCodeLineRow(
    line: DiffLineItem,
    renderedText: String,
    isContinuationChunk: Boolean,
    sharedRowWidth: Dp,
    horizontalScrollState: ScrollState,
    isLastInHunk: Boolean,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val bg = when (line.kind) {
        DiffLineKind.ADDITION -> colors.diffAddSurface
        DiffLineKind.DELETION -> colors.diffRemoveSurface
        DiffLineKind.CONTEXT -> colors.card
        DiffLineKind.NO_NEWLINE -> colors.groupedCard
    }
    val fg = when (line.kind) {
        DiffLineKind.ADDITION -> colors.diffAddForeground
        DiffLineKind.DELETION -> colors.diffRemoveForeground
        DiffLineKind.CONTEXT -> colors.foreground
        DiffLineKind.NO_NEWLINE -> colors.foregroundMuted
    }
    val shape = groupedRowShape(isFirst = false, isLast = isLastInHunk, radius = GoatTokens.CardRadius)

    Box(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(bg)
            .drawGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = false,
                drawBottom = isLastInHunk,
                radius = GoatTokens.CardRadius,
            )
            .then(
                if (onClick != null) {
                    Modifier.clickable(role = Role.Button, onClick = onClick)
                } else {
                    Modifier
                },
            )
            .horizontalScroll(horizontalScrollState),
    ) {
        Row(
            modifier = Modifier
                .width(sharedRowWidth)
                .background(bg)
                .padding(horizontal = 8.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = if (isContinuationChunk) "" else line.oldLine?.toString().orEmpty(),
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                textAlign = TextAlign.End,
                modifier = Modifier.width(34.dp),
            )
            Text(
                text = if (isContinuationChunk) "" else line.newLine?.toString().orEmpty(),
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                textAlign = TextAlign.End,
                modifier = Modifier.width(34.dp),
            )
            Text(
                text = renderedText,
                style = GoatTokens.MonoStyle,
                color = fg,
                softWrap = false,
                maxLines = 1,
            )
        }
    }
}

@Composable
fun DiffHunkCommentRow(
    comment: PrReviewCommentItem,
    isFirstInGroup: Boolean,
    isLastInHunk: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = groupedRowShape(isFirst = false, isLast = isLastInHunk, radius = GoatTokens.CardRadius)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(colors.groupedCard)
            .drawGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = false,
                drawBottom = isLastInHunk,
                radius = GoatTokens.CardRadius,
            ),
    ) {
        HorizontalDivider(
            thickness = GoatTokens.BorderWidth,
            color = if (isFirstInGroup) colors.border else colors.divider,
        )
        DiffReviewCommentCard(
            comment = comment,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
        )
    }
}

/**
 * Flat borderless review comment block (zero nested card borders per PHIL-01, >= 12sp floor).
 * Shared by both DiffViewer inline comments and PullRequests review timeline.
 */
@Composable
fun DiffReviewCommentCard(
    comment: PrReviewCommentItem,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = comment.author,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
                if (comment.line != null) {
                    Text(
                        text = "L${comment.line}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (!comment.resolved) {
                Text(
                    text = "Open",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
        Text(
            text = comment.body,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foreground,
        )
    }
}

private fun groupedRowShape(isFirst: Boolean, isLast: Boolean, radius: Dp): Shape =
    RoundedCornerShape(
        topStart = if (isFirst) radius else 0.dp,
        topEnd = if (isFirst) radius else 0.dp,
        bottomStart = if (isLast) radius else 0.dp,
        bottomEnd = if (isLast) radius else 0.dp,
    )

/**
 * Draws the grouped-container hairline frame AFTER child content using true rounded corner arcs
 * so opaque inner row fills never paint over borders and rounded corners stay continuous.
 */
private fun Modifier.drawGroupedFrameOverlay(
    borderColor: Color,
    drawTop: Boolean,
    drawBottom: Boolean,
    radius: Dp,
): Modifier = drawWithContent {
    drawContent()
    val stroke = GoatTokens.BorderWidth.toPx()
    val half = stroke / 2f
    val r = radius.toPx().coerceAtMost(minOf(size.width, size.height) / 2f)
    val left = half
    val right = size.width - half
    val top = half
    val bottom = size.height - half
    val style = Stroke(width = stroke)

    if (drawTop && drawBottom) {
        val path = Path().apply {
            addRoundRect(
                androidx.compose.ui.geometry.RoundRect(
                    left = left,
                    top = top,
                    right = right,
                    bottom = bottom,
                    radiusX = r,
                    radiusY = r,
                ),
            )
        }
        drawPath(path, color = borderColor, style = style)
        return@drawWithContent
    }

    val topOffset = if (drawTop) r else 0f
    val bottomOffset = if (drawBottom) r else 0f

    if (drawTop) {
        val topPath = Path().apply {
            moveTo(left, top + r)
            arcTo(Rect(left, top, left + 2f * r, top + 2f * r), 180f, 90f, false)
            lineTo(right - r, top)
            arcTo(Rect(right - 2f * r, top, right, top + 2f * r), 270f, 90f, false)
        }
        drawPath(topPath, color = borderColor, style = style)
    }

    if (drawBottom) {
        val bottomPath = Path().apply {
            moveTo(right, bottom - r)
            arcTo(Rect(right - 2f * r, bottom - 2f * r, right, bottom), 0f, 90f, false)
            lineTo(left + r, bottom)
            arcTo(Rect(left, bottom - 2f * r, left + 2f * r, bottom), 90f, 90f, false)
        }
        drawPath(bottomPath, color = borderColor, style = style)
    }

    drawLine(borderColor, Offset(left, topOffset), Offset(left, size.height - bottomOffset), strokeWidth = stroke)
    drawLine(borderColor, Offset(right, topOffset), Offset(right, size.height - bottomOffset), strokeWidth = stroke)
}

/**
 * RN `ReviewHeader` (`ReviewSheet.tsx:76-176`) 1:1 header chrome:
 * floating circular `<` back button, left-aligned section title (`Working tree`) + diff counts
 * (`+0 · -0`), and a single trailing floating pill hosting `...` (diff options) and git-branch
 * (`Git controls` popover).
 */
@Composable
fun ReviewScreenHeader(
    title: String,
    subtitle: String,
    sectionMenuItems: List<GoatMenuItem>,
    gitMenuItems: List<GoatMenuItem>,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var sectionMenuExpanded by remember { mutableStateOf(false) }
    var gitMenuExpanded by remember { mutableStateOf(false) }

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.HeaderHeight)
            .padding(horizontal = 11.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatHeaderCircleButton(
            icon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
            contentDescription = "Back",
            onClick = onBack,
        )

        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            Text(
                text = title,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = subtitle,
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }

        Box(
            modifier = Modifier
                .padding(end = 5.dp)
                .goatFloatingSurface(colors = colors, shape = CircleShape),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box {
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { sectionMenuExpanded = true }
                            .semantics {
                                contentDescription = "Select diff"
                                stateDescription = "Menu"
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.MoreHoriz,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(GoatLayout.HeaderIconSize),
                        )
                    }
                    GoatMenu(
                        expanded = sectionMenuExpanded,
                        onDismissRequest = { sectionMenuExpanded = false },
                        items = sectionMenuItems,
                        title = "Select diff",
                    )
                }

                Box {
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { gitMenuExpanded = true }
                            .semantics {
                                contentDescription = "Git controls"
                                stateDescription = "Menu"
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.CallSplit,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(GoatLayout.HeaderIconSize),
                        )
                    }
                    GoatMenu(
                        expanded = gitMenuExpanded,
                        onDismissRequest = { gitMenuExpanded = false },
                        items = gitMenuItems,
                        title = "Git controls",
                    )
                }
            }
        }
    }
}

/**
 * RN empty review band (`ThreadReview--empty-no-review-diffs.png`): left-aligned bold `"No changes"`
 * + muted scope detail above a full-width hairline divider, leaving clean open canvas below.
 */
@Composable
fun ReviewEmptyChangesBanner(
    scope: DiffScope,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val detail = when (scope) {
        DiffScope.WORKING_TREE -> "Staged, unstaged, and untracked files"
        DiffScope.STAGED -> "No staged changes ready to commit"
        DiffScope.BRANCH_BASE -> "No changes relative to branch base"
        DiffScope.TURN -> "No file changes recorded for this turn"
        DiffScope.COMMIT -> "No file changes recorded for this commit"
    }
    Column(modifier = modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = "No changes",
                style = MaterialTheme.typography.titleMedium.copy(
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = colors.foreground,
            )
            Text(
                text = detail,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
    }
}

/**
 * Selected diff line context for [ReviewAddCommentModalSheet].
 */
data class DiffLineCommentTarget(
    val filePath: String,
    val line: DiffLineItem,
) {
    val unifiedLineNumber: Int? get() = line.newLine ?: line.oldLine
    val selectionLabel: String
        get() = unifiedLineNumber?.let { "LINE $it" } ?: "FILE COMMENT"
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
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.sheet)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp)
            .padding(bottom = 28.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (showGrabber) {
            GoatSheetGrabber()
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatLayout.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = "Close" },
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
                        imageVector = Icons.Rounded.Close,
                        contentDescription = null,
                        tint = colors.icon,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
            Text(
                text = "Add Comment",
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                textAlign = TextAlign.Center,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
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
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "No selection",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontSize = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = colors.foreground,
                    )
                    Text(
                        text = "Select a diff line or range first.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
        } else {
            Column(
                modifier = Modifier.padding(horizontal = 4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = target?.selectionLabel
                        ?: if (!filePathFallback.isNullOrBlank()) "FILE COMMENT" else "REVIEW COMMENT",
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                    color = colors.foregroundMuted,
                )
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
                val lineBg = when (target.line.kind) {
                    DiffLineKind.ADDITION -> colors.diffAddSurface
                    DiffLineKind.DELETION -> colors.diffRemoveSurface
                    else -> colors.card
                }
                val lineFg = when (target.line.kind) {
                    DiffLineKind.ADDITION -> colors.diffAddForeground
                    DiffLineKind.DELETION -> colors.diffRemoveForeground
                    else -> colors.foreground
                }
                val prefix = when (target.line.kind) {
                    DiffLineKind.ADDITION -> "+"
                    DiffLineKind.DELETION -> "-"
                    else -> " "
                }
                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = lineBg,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = target.unifiedLineNumber?.toString().orEmpty(),
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundMuted,
                            textAlign = TextAlign.End,
                            modifier = Modifier.width(34.dp),
                        )
                        Text(
                            text = "$prefix${target.line.content}",
                            style = GoatTokens.MonoStyle,
                            color = lineFg,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "Comment",
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                OutlinedTextField(
                    value = commentText,
                    onValueChange = onCommentTextChange,
                    placeholder = {
                        Text(
                            text = "Leave a comment...",
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foregroundTertiary,
                        )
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
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 128.dp),
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                Button(
                    onClick = onSubmit,
                    enabled = commentText.trim().isNotEmpty(),
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.secondarySurface,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Comment" },
                ) {
                    Text("Comment", style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

/**
 * Modal bottom sheet wrapper around [ReviewAddCommentSheetBody] for inline presentation from
 * [DiffViewerScreen].
 */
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
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { GoatSheetGrabber() },
    ) {
        ReviewAddCommentSheetBody(
            target = target,
            commentText = commentText,
            onCommentTextChange = onCommentTextChange,
            onDismiss = onDismiss,
            onSubmit = onSubmit,
            showGrabber = false,
            filePathFallback = filePathFallback,
            scopeTitleFallback = scopeTitleFallback,
            allowGeneralComment = allowGeneralComment,
        )
    }
}
