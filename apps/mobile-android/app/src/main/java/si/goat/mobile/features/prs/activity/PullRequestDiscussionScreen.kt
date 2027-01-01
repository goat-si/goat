package si.goat.mobile.features.prs.activity

import si.goat.mobile.designsystem.components.UnsentText
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import androidx.compose.foundation.BorderStroke
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestCommentKind
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestThreadComment
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.ui.PullRequestCardHeader
import si.goat.mobile.features.prs.ui.PullRequestCircleButton
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * PR Discussion route screen (card presentation on Android per Stack.tsx:782-785).
 *
 * Ports apps/mobile/src/features/pull-requests/PullRequestDiscussionScreen.tsx:40-355.
 */
@Composable
internal fun PullRequestDiscussionRoute(
    route: GoatRoute.PullRequestDiscussion,
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val navigator = LocalGoatNavigator.current
    val target = remember(route.params) { PullRequestTarget.from(route.params) }
    val discussionId = remember(route.params) { PullRequestRoutes.discussionId(route.params) }

    if (target == null || discussionId == null) {
        Column(modifier = modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
            PullRequestCardHeader(
                title = tr("Discussion"),
                onBack = { navigator.goBack() },
            )
            Text(
                text = tr("This discussion is no longer available."),
                style = MaterialTheme.typography.bodyMedium,
                color = GoatTheme.colors.foregroundMuted,
                modifier = Modifier.padding(20.dp),
            )
        }
        return
    }

    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestDiscussionStateHolder", coreClient, target, discussionId)) { retainedScope ->
        PullRequestDiscussionStateHolder(
            target = target,
            discussionId = discussionId,
            coreClient = coreClient,
            scope = retainedScope,
        )
    }

    val isTopOfStack = navigator.topRoute == route
    var wasTop by remember { mutableStateOf(isTopOfStack) }

    LaunchedEffect(target) {
        PullRequestRefreshSignals.changes(target).collect { holder.refreshActivity() }
    }
    LaunchedEffect(target, discussionId) {
        holder.load()
    }
    LaunchedEffect(isTopOfStack) {
        if (isTopOfStack && !wasTop) {
            holder.onReturnFromEdit()
        }
        wasTop = isTopOfStack
    }

    val state by holder.uiState.collectAsStateWithLifecycle()

    PullRequestDiscussionScreenContent(
        target = target,
        state = state,
        onBack = { navigator.goBack() },
        onToggleResolved = holder::toggleResolved,
        onLoadMore = holder::loadMoreReplies,
        reply = holder.reply,
        onReplyBodyChange = holder::updateReplyBody,
        onPostReply = holder::postReply,
        displayedReactions = holder::displayedReactions,
        onToggleReaction = holder::toggleReaction,
        onEditOpening = holder::markExtraEditedIfNeeded,
        onDismissReactionError = holder::dismissReactionError,
        modifier = modifier,
    )
}

@Composable
internal fun PullRequestDiscussionScreenContent(
    target: PullRequestTarget,
    state: PullRequestDiscussionUiState,
    onBack: () -> Unit,
    onToggleResolved: () -> Unit,
    onLoadMore: () -> Unit,
    reply: UnsentText,
    onReplyBodyChange: (String) -> Unit,
    onPostReply: () -> Unit,
    displayedReactions: (String, List<PullRequestReaction>) -> List<PullRequestReaction>,
    onToggleReaction: (String, PullRequestReactionContent, Boolean) -> Unit,
    onEditOpening: (String) -> Unit,
    onDismissReactionError: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val thread = state.thread
    val resolveLabel = if (thread?.isResolved == true) tr("Unresolve") else tr("Resolve")

    PullRequestReactionErrorDialog(
        title = state.reactionErrorTitle,
        detail = state.reactionErrorDetail,
        onDismiss = onDismissReactionError,
    )

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        PullRequestCardHeader(
            title = tr("Discussion"),
            subtitle = "#${target.number}",
            onBack = onBack,
            actions = {
                if (state.canResolve && thread != null) {
                    PullRequestCircleButton(
                        icon = if (thread.isResolved) {
                            Icons.AutoMirrored.Rounded.Undo
                        } else {
                            Icons.Rounded.Check
                        },
                        contentDescription = resolveLabel,
                        enabled = !state.busy && !state.activityLoading,
                        onClick = onToggleResolved,
                    )
                }
            },
        )

        LazyColumn(
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 20.dp, vertical = 20.dp),
        ) {
            if (state.activityLoading && thread == null) {
                item(key = "discussion:loading") {
                    Box(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 32.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(
                            color = colors.foreground,
                            strokeWidth = 2.dp,
                            modifier = Modifier.size(24.dp),
                        )
                    }
                }
            }

            if (thread != null) {
                item(key = "discussion:header") {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(bottom = 16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (thread.path != null) {
                            Text(
                                text = if (thread.line != null) "${thread.path}:${thread.line}" else thread.path,
                                style = GoatTokens.MonoStyle,
                                color = colors.foregroundMuted,
                            )
                        }
                        Text(
                            text = buildString {
                                append(if (thread.isResolved) tr("Resolved") else tr("Unresolved"))
                                if (thread.isOutdated) append(" · " + tr("Outdated"))
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                        val filePath = thread.path
                        if (filePath != null) {
                            val fileRoute = remember(target, filePath) {
                                PullRequestRoutes.file(target = target, path = filePath)
                            }
                            if (navigator.canDraw(fileRoute)) {
                                Button(
                                    onClick = { navigator.navigate(fileRoute) },
                                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = colors.secondarySurface,
                                        contentColor = colors.onSecondarySurface,
                                    ),
                                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                ) {
                                    Text(tr("View file diff"), style = MaterialTheme.typography.labelLarge)
                                }
                            }
                        }
                    }
                }
            } else if (state.activityUnavailable != null) {
                item(key = "discussion:unavailable") {
                    Text(
                        text = state.activityUnavailable,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            } else if (!state.activityLoading) {
                item(key = "discussion:missing") {
                    Text(
                        text = tr("This discussion is no longer available."),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }

            items(items = state.comments, key = { "comment:${it.id}" }) { comment ->
                DiscussionCommentRow(
                    target = target,
                    comment = comment,
                    reactions = displayedReactions(comment.id, comment.reactions),
                    permissions = state.permissions,
                    onToggleReaction = { content, reacted -> onToggleReaction(comment.id, content, reacted) },
                    onEditOpening = { onEditOpening(comment.id) },
                )
            }

            if (state.nextCursor != null) {
                item(key = "discussion:load-more") {
                    Box(modifier = Modifier.fillMaxWidth().padding(top = 12.dp)) {
                        Button(
                            onClick = onLoadMore,
                            enabled = !state.busy,
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = colors.secondarySurface,
                                contentColor = colors.onSecondarySurface,
                            ),
                            elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                        ) {
                            Text(
                                text = if (state.busy) tr("Loading…") else tr("Load more replies"),
                                style = MaterialTheme.typography.labelLarge,
                            )
                        }
                    }
                }
            }

            val errorMessage = state.error ?: state.activityError?.takeIf { state.activityUnavailable == null }
            if (errorMessage != null) {
                item(key = "discussion:error") {
                    Text(
                        text = errorMessage,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.danger,
                        modifier = Modifier.padding(vertical = 12.dp),
                    )
                }
            }

            if (state.notice != null) {
                item(key = "discussion:notice") {
                    Text(
                        text = state.notice,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(vertical = 12.dp),
                    )
                }
            }
        }

        if (state.canReply) {
            DiscussionReplyComposer(
                body = reply.text,
                busy = state.busy || reply.isSending,
                onBodyChange = onReplyBodyChange,
                onPost = onPostReply,
            )
        }
    }
}

@Composable
private fun DiscussionCommentRow(
    target: PullRequestTarget,
    comment: PullRequestThreadComment,
    reactions: List<PullRequestReaction>,
    permissions: si.goat.mobile.features.prs.data.PullRequestPermissions,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    onEditOpening: () -> Unit,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                PullRequestAvatar(actor = comment.author, size = 28.dp)
                Text(
                    text = comment.author?.login ?: tr("Unknown author"),
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = PullRequestTime.relative(comment.createdAt),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            PullRequestMarkdownText(markdown = comment.body)
            PullRequestCommentFooter(
                target = target,
                commentId = comment.id,
                commentKind = PullRequestCommentKind.REVIEW_COMMENT,
                commentBody = comment.body,
                commentAuthor = comment.author,
                commentCanEdit = comment.canEdit,
                reactions = reactions,
                permissions = permissions,
                onToggleReaction = onToggleReaction,
                onEditOpening = onEditOpening,
            )
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

/** RN PullRequestDiscussionScreen.tsx:314-351: bottom capsule composer. */
@Composable
private fun DiscussionReplyComposer(
    body: String,
    busy: Boolean,
    onBodyChange: (String) -> Unit,
    onPost: () -> Unit,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(24.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 16.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 40.dp, max = 144.dp)
                        .padding(vertical = 8.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (body.isEmpty()) {
                        Text(
                            text = tr("Reply…"),
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foregroundMuted,
                        )
                    }
                    BasicTextField(
                        value = body,
                        onValueChange = onBodyChange,
                        enabled = !busy,
                        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                        cursorBrush = SolidColor(colors.foreground),
                        modifier = Modifier
                            .fillMaxWidth()
                            .semantics { contentDescription = tr("Discussion reply") },
                    )
                }
                Button(
                    onClick = onPost,
                    enabled = !busy && body.isNotBlank(),
                    shape = RoundedCornerShape(20.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier.heightIn(min = 40.dp),
                ) {
                    Text(
                        text = if (busy) tr("Posting…") else tr("Reply"),
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
        }
    }
}
