package si.goat.mobile.features.pullrequests.activity

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.SentimentSatisfied
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.features.pullrequests.data.PullRequestCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestEditComment
import si.goat.mobile.features.pullrequests.data.PullRequestEditField
import si.goat.mobile.features.pullrequests.data.PullRequestEditableCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestPermissions
import si.goat.mobile.features.pullrequests.data.PullRequestReaction
import si.goat.mobile.features.pullrequests.data.PullRequestReactionContent
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.ui.PullRequestMenu
import si.goat.mobile.features.pullrequests.ui.PullRequestMenuItem
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Reactions on the change request itself (where its description's reactions live).
 *
 * Ports apps/mobile/src/features/pull-requests/PullRequestReactions.tsx:117-134.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PullRequestReactions(
    reactions: List<PullRequestReaction>,
    canReact: Boolean,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (reactions.isEmpty() && !canReact) return
    FlowRow(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        PullRequestReactionPills(
            reactions = reactions,
            canReact = canReact,
            onToggleReaction = onToggleReaction,
        )
    }
}

/**
 * Reaction pills, add-reaction anchored menu, gated comment edit action, and error alert.
 *
 * Ports apps/mobile/src/features/pull-requests/PullRequestReactions.tsx:31-199.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PullRequestCommentFooter(
    target: PullRequestTarget,
    commentId: String,
    commentKind: PullRequestCommentKind,
    commentBody: String,
    commentAuthor: PullRequestActor?,
    commentCanEdit: Boolean?,
    reactions: List<PullRequestReaction>,
    permissions: PullRequestPermissions,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    modifier: Modifier = Modifier,
    onEditOpening: (() -> Unit)? = null,
) {
    val navigator = LocalGoatNavigator.current
    val editableKind = when (commentKind) {
        PullRequestCommentKind.ISSUE_COMMENT -> PullRequestEditableCommentKind.ISSUE_COMMENT
        PullRequestCommentKind.REVIEW_COMMENT -> PullRequestEditableCommentKind.REVIEW_COMMENT
        PullRequestCommentKind.REVIEW -> null
    }
    val editRoute = editableKind?.let { kind ->
        PullRequestRoutes.edit(
            target = target,
            field = PullRequestEditField.COMMENT,
            comment = PullRequestEditComment(
                id = commentId,
                kind = kind,
                body = commentBody,
                authorLogin = commentAuthor?.login,
            ),
        )
    }
    val canEdit = editableKind != null &&
        permissions.canEditComment(commentAuthor, commentCanEdit, commentKind) &&
        editRoute != null &&
        navigator.canDraw(editRoute)
    val canReact = permissions.canReactComment(commentKind)

    if (reactions.isEmpty() && !canReact && !canEdit) return

    FlowRow(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        PullRequestReactionPills(
            reactions = reactions,
            canReact = canReact,
            onToggleReaction = onToggleReaction,
        )
        if (canEdit && editRoute != null) {
            Spacer(Modifier.weight(1f, fill = false))
            Row(
                modifier = Modifier
                    .heightIn(min = 32.dp)
                    .clip(RoundedCornerShape(50))
                    .semantics(mergeDescendants = true) { contentDescription = "Edit comment" }
                    .clickable(role = Role.Button) {
                        onEditOpening?.invoke()
                        navigator.navigate(editRoute)
                    }
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Edit,
                    contentDescription = null,
                    tint = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = "Edit",
                    style = MaterialTheme.typography.labelMedium,
                    color = GoatTheme.colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
internal fun PullRequestReactionPills(
    reactions: List<PullRequestReaction>,
    canReact: Boolean,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    var menuOpen by remember { mutableStateOf(false) }

    reactions.forEach { reaction ->
        val tooltip = pullRequestReactionTooltip(reaction)
        val containerColor = if (reaction.viewerHasReacted) {
            colors.focus.copy(alpha = 0.12f)
        } else {
            colors.groupedCard
        }
        val borderColor = if (reaction.viewerHasReacted) colors.focus else colors.border
        Row(
            modifier = Modifier
                .heightIn(min = 32.dp)
                .clip(RoundedCornerShape(50))
                .background(containerColor)
                .border(GoatTokens.BorderWidth, borderColor, RoundedCornerShape(50))
                .semantics(mergeDescendants = true) {
                    contentDescription = tooltip
                    selected = reaction.viewerHasReacted
                }
                .clickable(enabled = canReact, role = Role.Button) {
                    onToggleReaction(reaction.content, !reaction.viewerHasReacted)
                }
                .padding(horizontal = 10.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = pullRequestReactionEmoji(reaction.content),
                style = MaterialTheme.typography.bodyMedium,
            )
            Text(
                text = reaction.count.toString(),
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
            )
        }
    }

    if (canReact) {
        Box {
            Row(
                modifier = Modifier
                    .heightIn(min = 32.dp)
                    .clip(RoundedCornerShape(50))
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(50))
                    .semantics(mergeDescendants = true) { contentDescription = "Add a reaction" }
                    .clickable(role = Role.Button) { menuOpen = true }
                    .padding(horizontal = 10.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Outlined.SentimentSatisfied,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
            val menuItems = PULL_REQUEST_REACTION_ORDER.map { content ->
                val reacted = reactions.any { it.content == content && it.viewerHasReacted }
                PullRequestMenuItem(
                    id = content.wire,
                    title = "${pullRequestReactionEmoji(content)}  ${pullRequestReactionName(content)}",
                    checked = reacted,
                )
            }
            PullRequestMenu(
                expanded = menuOpen,
                items = menuItems,
                onDismiss = { menuOpen = false },
                onSelect = { item ->
                    menuOpen = false
                    val content = PULL_REQUEST_REACTION_ORDER.firstOrNull { it.wire == item.id }
                        ?: return@PullRequestMenu
                    val reacted = reactions.any { it.content == content && it.viewerHasReacted }
                    onToggleReaction(content, !reacted)
                },
            )
        }
    }
}

@Composable
internal fun PullRequestReactionErrorDialog(
    title: String?,
    detail: String?,
    onDismiss: () -> Unit,
) {
    if (title == null) return
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = GoatTheme.colors.card,
        titleContentColor = GoatTheme.colors.foreground,
        textContentColor = GoatTheme.colors.foregroundMuted,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = { Text(detail.orEmpty(), style = MaterialTheme.typography.bodyMedium) },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text("OK", color = GoatTheme.colors.foreground)
            }
        },
    )
}
