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
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.outlined.Computer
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
import androidx.compose.ui.unit.sp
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
import si.goat.mobile.features.threads.ThreadChildKindBadge
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.resolveThreadChildKindBadgeColors
import si.goat.mobile.features.threads.threadChildKindIcon

private const val TURN_THREAD_CARDS_VISIBLE_LIMIT = 3
private val TURN_CARD_SHAPE = RoundedCornerShape(10.dp)
private val TURN_CARD_ICON_BOX_SHAPE = RoundedCornerShape(8.dp)
private val EmptyTurnCardMetadataFlow: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(emptyMap())
private val EmptyTurnCardWorkspaceFlow: StateFlow<WorkspaceSnapshot?> = MutableStateFlow(null)

/**
 * Inline child/launch cards rendered after a turn's answer, faithfully porting Desktop
 * (`apps/web/src/components/chat/TurnThreadCards.tsx`) and RN (`apps/mobile/src/features/threads/TurnThreadCards.tsx`),
 * with the unified [ThreadChildKindBadge] ("서브에이전트" vs "하위 스레드") so users immediately
 * distinguish subagent tasks from launched subthreads.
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
) {
    if (targets.isEmpty()) return
    // Key showAll by runId so live target updates don't collapse an expanded card list.
    var showAll by remember(runId) { mutableStateOf(false) }
    val initialPresentations = remember(targets, workspaceFlow, metadataFlow, currentEnvironmentId) {
        val ws = workspaceFlow?.value
        val meta = metadataFlow?.value.orEmpty()
        targets.map { resolveTurnThreadCardPresentation(it, ws, meta, currentEnvironmentId) }
    }
    val presentationsFlow = remember(targets, workspaceFlow, metadataFlow, currentEnvironmentId) {
        val wsFlow = workspaceFlow ?: EmptyTurnCardWorkspaceFlow
        val metaFlow = metadataFlow ?: EmptyTurnCardMetadataFlow
        combine(wsFlow, metaFlow) { ws, meta ->
            targets.map { resolveTurnThreadCardPresentation(it, ws, meta, currentEnvironmentId) }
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
            TurnThreadCardItem(
                presentation = presentation,
                colors = colors,
                onOpenThread = onOpenThread,
            )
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

@Composable
private fun TurnThreadCardItem(
    presentation: TurnThreadCardPresentation,
    colors: GoatColorTokens,
    onOpenThread: ((String) -> Unit)?,
) {
    val badgePalette = resolveThreadChildKindBadgeColors(presentation.childKind, colors)
    val leadingIcon = if (presentation.target.via == TurnThreadCardVia.SEND) {
        Icons.AutoMirrored.Rounded.ArrowForward
    } else {
        threadChildKindIcon(presentation.childKind)
    }
    val startedFallback = stringResource(
        if (presentation.target.via == TurnThreadCardVia.SEND) {
            R.string.turn_thread_card_messaged
        } else {
            R.string.turn_thread_card_started
        },
    )
    val detailLine = when {
        presentation.isDeleted -> stringResource(R.string.turn_thread_card_deleted)
        !presentation.detailExcerpt.isNullOrBlank() -> presentation.detailExcerpt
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
                    append(presentation.title)
                    if (statusLabel != null) append(", $statusLabel")
                    if (!presentation.hostLabel.isNullOrBlank()) append(", ${presentation.hostLabel}")
                }
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(32.dp)
                    .clip(TURN_CARD_ICON_BOX_SHAPE)
                    .background(badgePalette.container, TURN_CARD_ICON_BOX_SHAPE),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = leadingIcon,
                    contentDescription = null,
                    tint = badgePalette.foreground,
                    modifier = Modifier.size(16.dp),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = presentation.title,
                    fontSize = 14.sp,
                    lineHeight = 19.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    ThreadChildKindBadge(kind = presentation.childKind, colors = colors)
                    if (!presentation.hostLabel.isNullOrBlank() && !presentation.detailExcerpt.isNullOrBlank()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Computer,
                                contentDescription = null,
                                tint = colors.foregroundTertiary,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = presentation.hostLabel,
                                fontSize = 12.sp,
                                lineHeight = 17.sp,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    Text(
                        text = detailLine,
                        fontSize = 12.sp,
                        lineHeight = 17.sp,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
            }

            if (statusLabel != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(6.dp)
                            .clip(CircleShape)
                            .background(statusDotColor),
                    )
                    Text(
                        text = statusLabel,
                        fontSize = 12.sp,
                        lineHeight = 17.sp,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}
