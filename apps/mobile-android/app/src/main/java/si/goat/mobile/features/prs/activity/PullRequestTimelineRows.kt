package si.goat.mobile.features.prs.activity

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Commit
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestComment
import si.goat.mobile.features.prs.data.PullRequestCommit
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReviewThread
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestStatus
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.detail.PullRequestForgeActionStrings
import si.goat.mobile.features.prs.detail.forgeLocale
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private enum class TimelineIconTone { NEUTRAL, SUCCESS, DANGER }

/**
 * Timeline event row shell and Comment / Discussion / Commit rows.
 *
 * Ports apps/mobile/src/features/pull-requests/PullRequestTimeline.tsx:31-322 and
 * PullRequestEntryRow.tsx:1-17.
 */
@Composable
private fun TimelineEventRow(
    icon: ImageVector,
    tone: TimelineIconTone = TimelineIconTone.NEUTRAL,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val tint = when (tone) {
        TimelineIconTone.SUCCESS -> colors.statusOnline
        TimelineIconTone.DANGER -> colors.danger
        TimelineIconTone.NEUTRAL -> colors.foregroundMuted
    }
    val dividerColor = colors.divider
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .drawBehind {
                val railX = 16.dp.toPx()
                drawLine(
                    color = dividerColor,
                    start = Offset(railX, 0f),
                    end = Offset(railX, size.height),
                    strokeWidth = GoatTokens.BorderWidth.toPx(),
                )
            },
        horizontalArrangement = Arrangement.spacedBy(12.dp),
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
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = tint,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(top = 4.dp, bottom = 22.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
            content = content,
        )
    }
}

/** RN PullRequestTimeline.tsx:77-210. */
@Composable
internal fun TimelineCommentRow(
    target: PullRequestTarget,
    comment: PullRequestComment,
    reactions: List<PullRequestReaction>,
    permissions: PullRequestPermissions,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    onDismissReview: (() -> Unit)? = null,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    var expanded by remember(comment.id) { mutableStateOf(false) }
    val isLong = remember(comment.body) { isLongTimelineComment(comment.body) }
    val normalizedState = remember(comment.reviewState) {
        PullRequestStatus.normalizedReviewState(comment.reviewState)
    }
    val approved = normalizedState == "APPROVED"
    val changes = normalizedState == "CHANGES_REQUESTED"
    val actionSuffix = when {
        approved -> tr(" approved")
        changes -> tr(" requested changes")
        else -> tr(" commented")
    }

    TimelineEventRow(
        icon = when {
            approved -> Icons.Rounded.Check
            changes -> Icons.Rounded.Description
            else -> Icons.Rounded.ChatBubbleOutline
        },
        tone = when {
            approved -> TimelineIconTone.SUCCESS
            changes -> TimelineIconTone.DANGER
            else -> TimelineIconTone.NEUTRAL
        },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .semantics(mergeDescendants = true) { heading() },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            PullRequestAvatar(actor = comment.author, size = 22.dp)
            Text(
                text = buildAnnotatedString {
                    withStyle(SpanStyle(fontWeight = FontWeight.Medium, color = colors.foreground)) {
                        append(comment.author?.login ?: tr("Unknown author"))
                    }
                    withStyle(SpanStyle(color = colors.foregroundMuted)) {
                        append(actionSuffix)
                    }
                },
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = PullRequestTime.relative(comment.createdAt),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundTertiary,
            )
        }

        if (!comment.path.isNullOrBlank()) {
            Text(
                text = comment.path,
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }

        if (comment.body.isNotBlank()) {
            val renderedBody = if (isLong && !expanded) {
                collapsedTimelineCommentMarkdown(comment.body)
            } else {
                comment.body
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(GoatTokens.CardRadius))
                    .background(colors.groupedCard)
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = if (isLong && !expanded) {
                        Modifier.heightIn(max = 220.dp)
                    } else {
                        Modifier
                    },
                ) {
                    PullRequestMarkdownText(markdown = renderedBody)
                }
                if (isLong) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 36.dp)
                            .clickable(role = Role.Button) { expanded = !expanded }
                            .padding(vertical = 4.dp),
                        horizontalArrangement = Arrangement.Center,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = if (expanded) tr("Show less") else tr("Show more"),
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foreground,
                        )
                        Icon(
                            imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
        }

        PullRequestCommentFooter(
            target = target,
            commentId = comment.id,
            commentKind = comment.kind,
            commentBody = comment.body,
            commentAuthor = comment.author,
            commentCanEdit = comment.canEdit,
            reactions = reactions,
            permissions = permissions,
            onToggleReaction = onToggleReaction,
        )
        if (onDismissReview != null) {
            TextButton(onClick = onDismissReview, contentPadding = PaddingValues(horizontal = 0.dp)) {
                Text(PullRequestForgeActionStrings.dismissReview(forgeLocale()), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
            }
        }
    }
}

/** RN PullRequestTimeline.tsx:241-294. */
@Composable
internal fun TimelineDiscussionRow(
    target: PullRequestTarget,
    thread: PullRequestReviewThread,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val route = remember(target, thread.id) { PullRequestRoutes.discussion(target, thread.id) }
    val canOpen = navigator.canDraw(route)
    val firstComment = thread.comments.firstOrNull()
    val commentCount = thread.commentCount ?: thread.comments.size
    val statusText = buildString {
        append(if (thread.isResolved) tr("Resolved") else tr("Unresolved"))
        if (thread.isOutdated) append(" · " + tr("Outdated"))
        append(" · ")
        append(discussionCommentCountLabel(commentCount))
    }

    TimelineEventRow(
        icon = Icons.Rounded.ChatBubbleOutline,
        tone = if (thread.isResolved) TimelineIconTone.SUCCESS else TimelineIconTone.NEUTRAL,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .semantics(mergeDescendants = true) { heading() },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            PullRequestAvatar(actor = firstComment?.author, size = 22.dp)
            Text(
                text = buildAnnotatedString {
                    withStyle(SpanStyle(fontWeight = FontWeight.Medium, color = colors.foreground)) {
                        append(firstComment?.author?.login ?: tr("Unknown author"))
                    }
                    withStyle(SpanStyle(color = colors.foregroundMuted)) {
                        append(tr(" started a discussion"))
                    }
                },
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f),
            )
            if (firstComment != null) {
                Text(
                    text = PullRequestTime.relative(firstComment.createdAt),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundTertiary,
                )
            }
        }

        val cardModifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(GoatTokens.CardRadius))
            .background(colors.groupedCard)
            .let { base ->
                if (canOpen) {
                    val stateWord = if (thread.isResolved) "resolved" else "unresolved"
                    val where = thread.path ?: tr("the overview")
                    base
                        .semantics(mergeDescendants = true) {
                            contentDescription = tr("Open $stateWord discussion in $where")
                        }
                        .clickable(role = Role.Button) { navigator.navigate(route) }
                } else {
                    base
                }
            }
            .padding(12.dp)

        Column(
            modifier = cardModifier,
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (thread.path == null) {
                    Text(
                        text = tr("Overview"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Icon(
                        imageVector = Icons.Rounded.Description,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = if (thread.line != null) "${thread.path}:${thread.line}" else thread.path,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                }
                if (canOpen) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            Text(
                text = statusText,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
    }
}

/** RN PullRequestTimeline.tsx:296-322. */
@Composable
internal fun TimelineCommitRow(
    target: PullRequestTarget,
    commit: PullRequestCommit,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val route = remember(target, commit.oid) {
        PullRequestRoutes.file(target = target, path = "", commit = commit.oid)
    }
    val canOpen = navigator.canDraw(route)
    val shortOid = commit.oid.take(7)

    TimelineEventRow(icon = Icons.Rounded.Commit) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .let { base ->
                    if (canOpen) {
                        base
                            .semantics(mergeDescendants = true) {
                                contentDescription = tr("View commit $shortOid, ${commit.messageHeadline}")
                            }
                            .clickable(role = Role.Button) { navigator.push(route) }
                    } else {
                        base
                    }
                }
                .padding(vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            PullRequestAvatar(actor = commit.authors.firstOrNull(), size = 22.dp)
            Text(
                text = commit.messageHeadline,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = shortOid,
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
            )
        }
    }
}
