package si.goat.mobile.features.prs.activity

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.automirrored.rounded.FormatListBulleted
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.NorthEast
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import si.goat.mobile.features.prs.data.PullRequestReviewGuide
import si.goat.mobile.features.prs.data.PullRequestReviewGuideExcerpt
import si.goat.mobile.features.prs.data.PullRequestReviewGuideRun
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.ui.PullRequestMenuButton
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Reusable review guide UI blocks.
 *
 * Ports:
 * - apps/mobile/src/features/pull-requests/guide/GuideNotice.tsx:1-73
 * - apps/mobile/src/features/pull-requests/guide/GuideOutline.tsx:1-112
 * - apps/mobile/src/features/pull-requests/guide/ReviewGuideExcerpt.tsx:1-141
 */
@Composable
internal fun GuideNoticeCard(
    state: PullRequestGuideUiState,
    onRefresh: () -> Unit,
    onWrite: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val notice = state.notice
    if (notice.kind == GuideNoticeKind.READY) return

    val colors = GoatTheme.colors
    val compact = state.data?.guide != null
    val failed = notice.kind == GuideNoticeKind.FAILED || notice.kind == GuideNoticeKind.UNAVAILABLE
    val busy = notice.kind == GuideNoticeKind.LOADING || notice.kind == GuideNoticeKind.WRITING

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        modifier = modifier
            .fillMaxWidth()
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Column(
            modifier = Modifier.padding(if (compact) 16.dp else 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Icon(
                    imageVector = when {
                        failed -> Icons.Rounded.ErrorOutline
                        busy -> Icons.Rounded.Schedule
                        else -> Icons.AutoMirrored.Rounded.FormatListBulleted
                    },
                    contentDescription = null,
                    tint = if (failed) colors.danger else colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    text = if (compact) tr(notice.title) else tr("Review guide"),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            }

            Box(
                modifier = if (compact) Modifier else Modifier.heightIn(min = 76.dp),
            ) {
                Text(
                    text = tr.phrase(notice.description),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                if (state.canWrite || busy || notice.kind == GuideNoticeKind.UNAVAILABLE) {
                    val container = if (compact) colors.card else colors.primary
                    val contentColor = if (compact) colors.foreground else colors.onPrimary
                    Button(
                        onClick = {
                            if (notice.kind == GuideNoticeKind.UNAVAILABLE) onRefresh() else onWrite()
                        },
                        enabled = !busy,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = container,
                            contentColor = contentColor,
                            disabledContainerColor = container.copy(alpha = 0.6f),
                            disabledContentColor = contentColor.copy(alpha = 0.7f),
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.heightIn(min = 44.dp),
                    ) {
                        if (busy) {
                            CircularProgressIndicator(
                                color = contentColor,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(Modifier.width(8.dp))
                        }
                        Text(tr(notice.action), style = MaterialTheme.typography.labelLarge)
                    }
                } else {
                    Text(
                        text = if (notice.kind == GuideNoticeKind.FAILED) {
                            tr("Reconnect or ask someone with write access to retry.")
                        } else {
                            tr("Writing a guide requires a connection and write access.")
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.weight(1f),
                    )
                }

                val runningRun = state.data?.run as? PullRequestReviewGuideRun.Running
                if (notice.kind == GuideNoticeKind.WRITING && runningRun != null) {
                    val startedText = remember(runningRun.startedAt) {
                        formatStartedTime(runningRun.startedAt)
                    }
                    if (startedText != null) {
                        Text(
                            text = tr("Started $startedText"),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(start = 12.dp),
                        )
                    }
                }
            }
        }
    }
}

private fun formatStartedTime(iso: String): String? {
    val millis = PullRequestTime.epochMillisOrNull(iso) ?: return null
    return DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(millis))
}

/** RN guide/GuideOutline.tsx:12-112. */
@Composable
internal fun GuideOutlineSection(
    guide: PullRequestReviewGuide,
    wordWrap: Boolean,
    canOpenStop: (Int) -> Boolean,
    onOpenStop: (Int) -> Unit,
    onToggleWordWrap: () -> Unit,
    onRewrite: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val uniqueFiles = remember(guide) { guide.stops.flatMap(::stopFilePaths).distinct() }
    val menuItems = remember(wordWrap, onRewrite != null, tr) {
        buildList {
            add(PullRequestMenuItem(id = "word-wrap", title = tr("Word wrap"), checked = wordWrap))
            if (onRewrite != null) {
                add(PullRequestMenuItem(id = "rewrite", title = tr("Rewrite guide")))
            }
        }
    }

    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(bottom = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = tr(if (guide.stops.size == 1) tr("1 stop") else tr("${guide.stops.size} stops")),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Text(
                    text = tr(if (uniqueFiles.size == 1) tr("through 1 file") else tr("through ${uniqueFiles.size} files")),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            PullRequestMenuButton(
                contentDescription = tr("Guide options"),
                icon = Icons.Rounded.MoreHoriz,
                items = menuItems,
                onSelect = { item ->
                    when (item.id) {
                        "word-wrap" -> onToggleWordWrap()
                        "rewrite" -> onRewrite?.invoke()
                    }
                },
            )
        }

        val intro = guide.stops.firstOrNull()?.summary
        if (!intro.isNullOrBlank()) {
            PullRequestMarkdownText(
                markdown = intro,
                modifier = Modifier.padding(bottom = 20.dp),
            )
        }

        guide.stops.forEachIndexed { position, stop ->
            val paths = remember(stop) { stopFilePaths(stop) }
            val firstFile = paths.firstOrNull()?.substringAfterLast('/') ?: tr("Context")
            val subtitle = if (paths.size > 1) "$firstFile +${paths.size - 1}" else firstFile
            val openable = canOpenStop(position)

            val hasNext = position < guide.stops.lastIndex
            val dividerColor = colors.divider
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .drawBehind {
                        if (hasNext) {
                            val railX = 16.dp.toPx()
                            drawLine(
                                color = dividerColor,
                                start = Offset(railX, 32.dp.toPx()),
                                end = Offset(railX, size.height),
                                strokeWidth = GoatTokens.BorderWidth.toPx(),
                            )
                        }
                    }
                    .let { base ->
                        if (openable) {
                            base
                                .semantics(mergeDescendants = true) {
                                    contentDescription = tr("Stop ${position + 1}: ${stop.title}")
                                }
                                .clickable(role = Role.Button) { onOpenStop(position) }
                        } else {
                            base
                        }
                    },
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Box(
                    modifier = Modifier.width(32.dp),
                    contentAlignment = Alignment.TopCenter,
                ) {
                    Box(
                        modifier = Modifier
                            .size(32.dp)
                            .clip(CircleShape)
                            .background(colors.groupedCard)
                            .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = (position + 1).toString(),
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.foreground,
                        )
                    }
                }

                Column(
                    modifier = Modifier
                        .weight(1f)
                        .padding(top = 2.dp, bottom = 24.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = stop.title,
                        style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (stop.attention != null) {
                            Icon(
                                imageVector = Icons.Rounded.Visibility,
                                contentDescription = null,
                                tint = colors.warning,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                        Text(
                            text = subtitle,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }

                if (openable) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.padding(top = 6.dp).size(18.dp),
                    )
                }
            }
        }

        if (guide.stops.isNotEmpty() && canOpenStop(0)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                TextButton(
                    onClick = { onOpenStop(0) },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = tr("Start tour"),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                    Spacer(Modifier.width(6.dp))
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.ArrowForward,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
    }
}

/** RN guide/ReviewGuideExcerpt.tsx:19-141. */
@Composable
internal fun ReviewGuideExcerptCard(
    excerpt: PullRequestReviewGuideExcerpt,
    fileRows: List<GuideDiffRow>?,
    loading: Boolean,
    wordWrap: Boolean,
    onOpen: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val slice = remember(fileRows, excerpt) {
        if (fileRows == null) emptyList() else extractGuideExcerptRows(fileRows, excerpt)
    }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (excerpt.caption.isNotBlank()) {
            PullRequestMarkdownText(markdown = excerpt.caption)
        }
        Surface(
            shape = RoundedCornerShape(12.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                val headerModifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 44.dp)
                    .let { base ->
                        if (onOpen != null) {
                            base
                                .semantics(mergeDescendants = true) {
                                    contentDescription = tr("Open ${excerpt.path} at line ${excerpt.start} in full diff")
                                }
                                .clickable(role = Role.Button, onClick = onOpen)
                        } else {
                            base
                        }
                    }
                    .padding(horizontal = 12.dp, vertical = 8.dp)

                Row(
                    modifier = headerModifier,
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = excerpt.path,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Text(
                        text = "${excerpt.start}–${excerpt.end}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                    if (onOpen != null) {
                        Icon(
                            imageVector = Icons.Rounded.NorthEast,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

                if (slice.isNotEmpty()) {
                    val codeModifier = if (wordWrap) {
                        Modifier.fillMaxWidth()
                    } else {
                        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())
                    }
                    Column(
                        modifier = codeModifier
                            .let { base -> if (onOpen != null) base.clickable(onClick = onOpen) else base }
                            .padding(vertical = 4.dp),
                    ) {
                        slice.forEach { row ->
                            val (bg, fg, prefix) = when (row.kind) {
                                GuideDiffRowKind.ADDITION -> Triple(colors.diffAddSurface, colors.diffAddForeground, "+")
                                GuideDiffRowKind.DELETION -> Triple(colors.diffRemoveSurface, colors.diffRemoveForeground, "-")
                                GuideDiffRowKind.CONTEXT -> Triple(Color.Transparent, colors.foreground, " ")
                            }
                            val lineNumber = (row.newLine ?: row.oldLine)?.toString().orEmpty()
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(bg)
                                    .padding(horizontal = 10.dp, vertical = 2.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    text = lineNumber.padStart(4),
                                    style = GoatTokens.MonoStyle,
                                    color = colors.foregroundTertiary,
                                    maxLines = 1,
                                )
                                Text(
                                    text = "$prefix${row.text}",
                                    style = GoatTokens.MonoStyle,
                                    color = fg,
                                    softWrap = wordWrap,
                                    maxLines = if (wordWrap) Int.MAX_VALUE else 1,
                                )
                            }
                        }
                    }
                } else {
                    Text(
                        text = if (loading) {
                            tr("Loading ${excerpt.path}…")
                        } else {
                            tr("${excerpt.path}:${excerpt.start}–${excerpt.end} is not in the loaded diff.")
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            }
        }
    }
}
