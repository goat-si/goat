package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.NorthEast
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import si.goat.mobile.R
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadListItemMetadata

private const val TURN_THREAD_CARDS_VISIBLE_LIMIT = 3
private val TURN_CARD_SHAPE = RoundedCornerShape(10.dp)
private val TURN_CARD_ICON_BOX_SHAPE = RoundedCornerShape(8.dp)
private val EmptyTurnCardMetadataFlow: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(emptyMap())
private val EmptyTurnCardWorkspaceFlow: StateFlow<WorkspaceSnapshot?> = MutableStateFlow(null)

/**
 * Inline thread cards rendered after a turn's answer, faithfully matching Desktop
 * (`apps/web/src/components/chat/TurnThreadCards.tsx:50-169`) and RN
 * (`apps/mobile/src/features/threads/TurnThreadCards.tsx:160-226`):
 * neutral muted leading icon square, 1-line title + 1-line muted detail, and compact trailing
 * status dot + label + chevron (zero loud kind badge pills).
 */
@Composable
internal fun TurnThreadCardsView(
    runId: String,
    targets: List<TurnThreadCardTarget>,
    workspaceFlow: StateFlow<WorkspaceSnapshot>?,
    metadataFlow: StateFlow<Map<String, ThreadListItemMetadata>>?,
    currentEnvironmentId: String?,
    onOpenThread: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
    currentMachine: String? = null,
    onOpenBot: ((CrossThreadBot) -> Unit)? = null,
) {
    if (targets.isEmpty()) return
    // Key showAll by runId so live target updates don't collapse an expanded card list.
    var showAll by remember(runId) { mutableStateOf(false) }
    val initialPresentations = remember(targets, workspaceFlow, metadataFlow, currentEnvironmentId, currentMachine) {
        val ws = workspaceFlow?.value
        val meta = metadataFlow?.value.orEmpty()
        targets.map { resolveTurnThreadCardPresentation(it, ws, meta, currentEnvironmentId, currentMachine) }
    }
    val presentationsFlow = remember(targets, workspaceFlow, metadataFlow, currentEnvironmentId, currentMachine) {
        val wsFlow = workspaceFlow ?: EmptyTurnCardWorkspaceFlow
        val metaFlow = metadataFlow ?: EmptyTurnCardMetadataFlow
        combine(wsFlow, metaFlow) { ws, meta ->
            targets.map { resolveTurnThreadCardPresentation(it, ws, meta, currentEnvironmentId, currentMachine) }
        }.distinctUntilChanged()
    }
    val presentations by presentationsFlow.collectAsStateWithLifecycle(initialValue = initialPresentations)
    val shown = if (showAll) presentations else presentations.take(TURN_THREAD_CARDS_VISIBLE_LIMIT)
    val hidden = (presentations.size - shown.size).coerceAtLeast(0)
    val colors = GoatTheme.colors

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        shown.forEach { presentation ->
            val bot = presentation.bot
            if (bot != null) {
                TurnBotCardItem(runId, bot, presentation, crossThreadOpen(bot, presentation.openTargetId, onOpenBot, onOpenThread))
            } else {
                TurnThreadCardItem(presentation = presentation, colors = colors, onOpenThread = onOpenThread)
            }
        }
        if (hidden > 0) {
            Text(
                text = stringResource(R.string.turn_thread_card_more, hidden),
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                modifier = Modifier
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(role = Role.Button, onClick = { showAll = true })
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
    }
}

/** A bot the turn wrote to: its face, its name and what it was told. */
@Composable
private fun TurnBotCardItem(
    runId: String,
    bot: CrossThreadBot,
    presentation: TurnThreadCardPresentation,
    onOpen: (() -> Unit)?,
) {
    val isSend = presentation.target.via == TurnThreadCardVia.SEND
    val fallback = stringResource(if (isSend) R.string.turn_thread_card_messaged else R.string.turn_thread_card_started)
    val said = presentation.messagePreview ?: fallback
    CrossThreadRow(
        key = "$runId:${presentation.target.nodeId.orEmpty()}:${presentation.target.threadId}",
        bot = bot,
        title = if (isSend) stringResource(R.string.b27_cross_thread_sent_to, bot.name) else bot.name,
        machine = presentation.hostLabel,
        preview = said,
        // Beside a bot only what is unusual shows: one that finished or has nothing to do says nothing.
        status = when (presentation.status) {
            TurnThreadCardStatus.WORKING -> stringResource(R.string.turn_thread_card_status_working)
            TurnThreadCardStatus.WAITING -> stringResource(R.string.b27_cross_thread_needs_you)
            TurnThreadCardStatus.FAILED -> stringResource(R.string.turn_thread_card_status_failed)
            TurnThreadCardStatus.DONE, TurnThreadCardStatus.IDLE, null -> null
        },
        onOpen = onOpen,
    ) {
        Text(
            text = presentation.target.messagePreview ?: fallback,
            style = MaterialTheme.typography.bodyMedium,
            color = GoatTheme.colors.foreground,
        )
    }
}

@Composable
private fun TurnThreadCardItem(
    presentation: TurnThreadCardPresentation,
    colors: GoatColorTokens,
    onOpenThread: ((String) -> Unit)?,
) {
    val leadingIcon = if (presentation.target.via == TurnThreadCardVia.SEND) {
        Icons.Rounded.ChatBubbleOutline
    } else {
        Icons.Rounded.NorthEast
    }
    val startedFallback = stringResource(
        if (presentation.target.via == TurnThreadCardVia.SEND) {
            R.string.turn_thread_card_messaged
        } else {
            R.string.turn_thread_card_started
        },
    )
    // A thread whose title nothing here knows is told apart by what was said to it.
    val title = if (presentation.isTitleKnown || presentation.childKind == ThreadChildKind.SUBAGENT) {
        presentation.title
    } else {
        stringResource(R.string.b23t_another_thread)
    }
    // A card for a message says what was sent; one for a thread this turn started says where that thread is now.
    val excerpt = presentation.messagePreview.takeIf { presentation.target.via == TurnThreadCardVia.SEND } ?: presentation.detailExcerpt
    val detailLine = when {
        presentation.isDeleted -> stringResource(R.string.turn_thread_card_deleted)
        !excerpt.isNullOrBlank() && !presentation.hostLabel.isNullOrBlank() -> "${presentation.hostLabel} · $excerpt"
        !excerpt.isNullOrBlank() -> excerpt
        presentation.openTargetId == null && !presentation.hostLabel.isNullOrBlank() ->
            stringResource(R.string.turn_thread_card_on_host, presentation.hostLabel)
        !presentation.hostLabel.isNullOrBlank() -> "${presentation.hostLabel} · $startedFallback"
        else -> startedFallback
    }
    val statusLabel = presentation.status?.let { status ->
        stringResource(
            when (status) {
                TurnThreadCardStatus.WORKING -> R.string.turn_thread_card_status_working
                TurnThreadCardStatus.WAITING -> R.string.turn_thread_card_status_waiting
                TurnThreadCardStatus.DONE -> R.string.turn_thread_card_status_done
                TurnThreadCardStatus.FAILED -> R.string.turn_thread_card_status_failed
                TurnThreadCardStatus.IDLE -> R.string.turn_thread_card_status_idle
            },
        )
    }
    val statusDotColor = when (presentation.status) {
        TurnThreadCardStatus.WORKING -> colors.focus
        TurnThreadCardStatus.WAITING -> colors.warning
        TurnThreadCardStatus.DONE -> colors.statusOnline
        TurnThreadCardStatus.FAILED -> colors.danger
        TurnThreadCardStatus.IDLE, null -> colors.foregroundTertiary
    }
    val openId = presentation.openTargetId?.takeIf { onOpenThread != null }

    Surface(
        shape = TURN_CARD_SHAPE,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(TURN_CARD_SHAPE)
            .then(
                if (openId != null) {
                    Modifier.clickable(role = Role.Button, onClick = { onOpenThread?.invoke(openId) })
                } else {
                    Modifier
                },
            )
            .semantics(mergeDescendants = true) {
                contentDescription = buildString {
                    append(title)
                    if (statusLabel != null) append(", $statusLabel")
                    if (!presentation.hostLabel.isNullOrBlank()) append(", ${presentation.hostLabel}")
                    if (!excerpt.isNullOrBlank()) append(", $excerpt")
                }
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(32.dp)
                    .clip(TURN_CARD_ICON_BOX_SHAPE)
                    .background(colors.groupedCard, TURN_CARD_ICON_BOX_SHAPE),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = leadingIcon,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = title,
                    style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = detailLine,
                    style = ThreadWorkLogMetrics.ProseNoteStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (statusLabel != null || openId != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    if (statusLabel != null) {
                        Box(
                            modifier = Modifier
                                .size(6.dp)
                                .clip(CircleShape)
                                .background(statusDotColor),
                        )
                        Text(
                            text = statusLabel,
                            style = ThreadWorkLogMetrics.ProseNoteStyle,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                    if (openId != null) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                            contentDescription = null,
                            tint = colors.foregroundTertiary,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
        }
    }
}
