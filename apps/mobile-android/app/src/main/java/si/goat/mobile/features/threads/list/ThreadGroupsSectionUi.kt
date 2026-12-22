package si.goat.mobile.features.threads.list

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.isSubagentExcludedFromThreadsList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton

@Composable
private fun rememberGroupsKorean(): Boolean {
    val config = LocalConfiguration.current
    val locale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    return GoatTokens.isKoreanLocale(locale) || GoatTokens.isKoreanLocale(Locale.getDefault())
}

private fun localizeRole(role: ThreadGroupRole, ko: Boolean): String = when (role) {
    ThreadGroupRole.PARENT -> if (ko) "상위" else "Parent"
    ThreadGroupRole.CHILD -> if (ko) "하위" else "Child"
    ThreadGroupRole.MEMBER -> if (ko) "멤버" else "Member"
    ThreadGroupRole.UNKNOWN -> if (ko) "스레드" else "Thread"
}

private fun localizeAttentionKind(kind: ChannelAttentionKind, ko: Boolean): String = when (kind) {
    ChannelAttentionKind.QUESTION -> if (ko) "질문" else "Question"
    ChannelAttentionKind.APPROVAL -> if (ko) "승인 필요" else "Approval"
    ChannelAttentionKind.SIGN_IN -> if (ko) "로그인 필요" else "Sign in"
    ChannelAttentionKind.FAILED -> if (ko) "실패" else "Failed"
    ChannelAttentionKind.FINISHED -> if (ko) "완료" else "Finished"
    ChannelAttentionKind.UNKNOWN -> if (ko) "알림" else "Notice"
}

private data class ForceStopTarget(
    val threadId: String,
    val title: String,
    val machineId: String,
    val ownerMachine: String,
)

/**
 * Compact live bot attention strip backed by `subscribe_attention` (`U-P0-13`).
 * Mount point: top of the Threads list container (`ThreadsListV2Partition.kt` / `ThreadsListScreen.kt`,
 * outside strict AND-20-19F ownership).
 */
@Composable
internal fun LiveAttentionStrip(
    state: LiveAttentionUiState,
    onOpenThread: (threadId: String) -> Unit,
    onDismissEvent: (eventId: String) -> Unit,
    onDismissGap: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val visible = state.visibleEvents
    if (visible.isEmpty() && state.gap == null) return
    val colors = GoatTheme.colors
    val ko = rememberGroupsKorean()

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = if (ko) "확인이 필요해요 (${visible.size})" else "Needs attention (${visible.size})",
                style = MaterialTheme.typography.labelLarge,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                color = colors.foregroundMuted,
                modifier = Modifier.semantics { heading() },
            )
            state.gap?.let { gap ->
                Row(
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = if (ko) {
                            "이전 알림 일부가 생략되었습니다 (#${gap.from}–#${gap.to})."
                        } else {
                            "Earlier attention events were dropped (#${gap.from}–#${gap.to})."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.warning,
                        modifier = Modifier.weight(1f),
                    )
                    if (onDismissGap != null) {
                        IconButton(onClick = onDismissGap) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = if (ko) "누락 안내 닫기" else "Dismiss gap notice",
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
            }
            visible.forEachIndexed { index, event ->
                if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button) { onOpenThread(event.threadId) },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = "${event.botName} \u00b7 ${localizeAttentionKind(event.kind, ko)}",
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = event.threadId,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    IconButton(onClick = { onDismissEvent(event.eventId) }) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = if (ko) "알림 닫기" else "Dismiss attention",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }
}

/**
 * Phase 3A Manual Thread Groups section with collapsible sections, folded urgent rows,
 * inline Orchestration Board with confirmed Force Stop, and Create / Rename / Move / Delete actions
 * (`U-P0-13`, mirroring Web `ThreadGroupSections.tsx` & RN `MobileThreadGroupsSection.tsx`).
 *
 * Mount point: inside the Threads list container (`ThreadsListV2Partition.kt` / `ThreadsListScreen.kt`,
 * outside strict AND-20-19F ownership).
 */
@Composable
internal fun ThreadGroupsSection(
    state: ThreadGroupsUiState,
    cards: List<ThreadGroupCardInfo>,
    onOpenThread: (threadId: String) -> Unit,
    onToggleCollapse: (groupId: String) -> Unit,
    onToggleBoard: (groupId: String) -> Unit,
    onCreateGroup: (title: String) -> Unit,
    onRenameGroup: (groupId: String, newTitle: String, expectedRevision: Long) -> Unit,
    onMoveGroup: (groupId: String, targetPosition: Int) -> Unit,
    onDeleteGroup: (groupId: String, expectedRevision: Long) -> Unit,
    onForceStop: (threadId: String, machineId: String, ownerMachine: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val ko = rememberGroupsKorean()
    var showCreateDialog by remember { mutableStateOf(false) }
    var renamingGroup by remember { mutableStateOf<ThreadGroupRecord?>(null) }
    var deletingGroup by remember { mutableStateOf<ThreadGroupRecord?>(null) }
    var confirmForceStop by remember { mutableStateOf<ForceStopTarget?>(null) }

    val cardLookup = remember(cards) {
        buildMap<String, ThreadGroupCardInfo> {
            cards.forEach { card ->
                put("${card.machineId.orEmpty()}:${card.threadId}", card)
                put(":${card.threadId}", card)
            }
        }
    }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = if (ko) "스레드 그룹" else "Thread groups",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            TextButton(
                onClick = { showCreateDialog = true },
                enabled = !state.creatingGroup,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Icon(Icons.Outlined.Add, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(16.dp))
                Text(
                    text = if (ko) "새 그룹" else "New group",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                    modifier = Modifier.padding(start = 4.dp),
                )
            }
        }

        if (state.errorMessage != null) {
            Text(
                text = state.errorMessage,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
            )
        }

        if (state.groups.isEmpty()) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Text(
                    text = if (ko) "아직 만든 스레드 그룹이 없습니다." else "No thread groups yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(16.dp),
                )
            }
        } else {
            state.groups.forEachIndexed { index, group ->
                ThreadGroupCardSection(
                    group = group,
                    index = index,
                    totalGroups = state.groups.size,
                    collapsed = group.groupId in state.collapsedGroupIds,
                    boardOpen = state.activeBoardGroupId == group.groupId,
                    busy = group.groupId in state.busyGroupIds,
                    stoppingThreadIds = state.stoppingThreadIds,
                    cardLookup = cardLookup,
                    ko = ko,
                    onToggleCollapse = { onToggleCollapse(group.groupId) },
                    onToggleBoard = { onToggleBoard(group.groupId) },
                    onOpenThread = onOpenThread,
                    onRequestRename = { renamingGroup = group },
                    onMoveUp = { if (index > 0) onMoveGroup(group.groupId, index - 1) },
                    onMoveDown = { if (index < state.groups.lastIndex) onMoveGroup(group.groupId, index + 1) },
                    onRequestDelete = { deletingGroup = group },
                    onRequestForceStop = { tid, title, mid ->
                        confirmForceStop = ForceStopTarget(tid, title, mid, group.ownerMachine)
                    },
                )
            }
        }
    }

    if (showCreateDialog) {
        GroupTitleInputDialog(
            title = if (ko) "새 스레드 그룹" else "New thread group",
            initialValue = "",
            confirmLabel = if (ko) "만들기" else "Create",
            cancelLabel = if (ko) "취소" else "Cancel",
            placeholder = if (ko) "그룹 이름" else "Group title",
            onDismiss = { showCreateDialog = false },
            onConfirm = { name ->
                showCreateDialog = false
                onCreateGroup(name)
            },
        )
    }

    renamingGroup?.let { target ->
        GroupTitleInputDialog(
            title = if (ko) "그룹 이름 변경" else "Rename group",
            initialValue = target.title.orEmpty(),
            confirmLabel = if (ko) "저장" else "Save",
            cancelLabel = if (ko) "취소" else "Cancel",
            placeholder = if (ko) "그룹 이름" else "Group title",
            onDismiss = { renamingGroup = null },
            onConfirm = { newTitle ->
                renamingGroup = null
                onRenameGroup(target.groupId, newTitle, target.revision)
            },
        )
    }

    deletingGroup?.let { target ->
        val label = target.title ?: target.groupId
        AlertDialog(
            onDismissRequest = { deletingGroup = null },
            containerColor = colors.card,
            tonalElevation = 0.dp,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { Text(if (ko) "그룹 삭제" else "Delete group") },
            text = {
                Text(
                    if (ko) "\"$label\" 그룹을 삭제할까요? 안의 스레드는 삭제되지 않습니다."
                    else "Delete group \"$label\"? Threads inside it are kept.",
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        deletingGroup = null
                        onDeleteGroup(target.groupId, target.revision)
                    },
                ) { Text(if (ko) "삭제" else "Delete", color = colors.danger) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = { deletingGroup = null },
                ) { Text(if (ko) "취소" else "Cancel", color = colors.foreground) }
            },
        )
    }

    confirmForceStop?.let { target ->
        AlertDialog(
            onDismissRequest = { confirmForceStop = null },
            containerColor = colors.card,
            tonalElevation = 0.dp,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { Text(if (ko) "스레드를 강제 중지할까요?" else "Force stop thread?") },
            text = {
                Text(
                    if (ko) "\"${target.title}\" 실행을 즉시 중지하고 대기열을 보류합니다."
                    else "Immediately stop \"${target.title}\" and hold its queue?",
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        confirmForceStop = null
                        onForceStop(target.threadId, target.machineId, target.ownerMachine)
                    },
                ) { Text(if (ko) "강제 중지" else "Force stop", color = colors.danger) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = { confirmForceStop = null },
                ) { Text(if (ko) "취소" else "Cancel", color = colors.foreground) }
            },
        )
    }
}

@Composable
private fun ThreadGroupCardSection(
    group: ThreadGroupRecord,
    index: Int,
    totalGroups: Int,
    collapsed: Boolean,
    boardOpen: Boolean,
    busy: Boolean,
    stoppingThreadIds: Set<String>,
    cardLookup: Map<String, ThreadGroupCardInfo>,
    ko: Boolean,
    onToggleCollapse: () -> Unit,
    onToggleBoard: () -> Unit,
    onOpenThread: (String) -> Unit,
    onRequestRename: () -> Unit,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
    onRequestDelete: () -> Unit,
    onRequestForceStop: (threadId: String, title: String, machineId: String) -> Unit,
) {
    val colors = GoatTheme.colors
    var menuOpen by remember { mutableStateOf(false) }
    val resolvedMembers = group.members.map { member ->
        val card = cardLookup["${member.machineId}:${member.threadId}"] ?: cardLookup[":${member.threadId}"]
        member to card
    }
    val runningCount = resolvedMembers.count { it.second?.status == "running" }
    val openPrCount = resolvedMembers.sumOf { it.second?.openPrCount ?: 0 }
    val urgentMembers = resolvedMembers.filter { (_, card) -> card?.status == "running" || card?.needsYou == true }
    val label = group.title?.takeIf { it.isNotBlank() } ?: if (ko) "스레드 그룹 (${group.members.size})" else "Thread group (${group.members.size})"
    val subtitleParts = buildList {
        add(if (ko) "스레드 ${group.members.size}개" else "${group.members.size} threads")
        if (runningCount > 0) add(if (ko) "실행 중 $runningCount" else "$runningCount running")
        if (openPrCount > 0) add("PR $openPrCount")
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button, onClick = onToggleCollapse),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = if (collapsed) Icons.AutoMirrored.Rounded.KeyboardArrowRight else Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = label,
                            style = MaterialTheme.typography.bodyLarge,
                            fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = subtitleParts.joinToString(" \u00b7 "),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                AutomationPillButton(
                    label = if (ko) "보드" else "Board",
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    primary = boardOpen,
                    enabled = !busy,
                    selectedState = boardOpen,
                    onClick = onToggleBoard,
                )
                Box {
                    IconButton(onClick = { menuOpen = true }, enabled = !busy) {
                        Icon(
                            imageVector = Icons.Outlined.MoreVert,
                            contentDescription = if (ko) "그룹 메뉴" else "Group actions",
                            tint = colors.foregroundMuted,
                        )
                    }
                    DropdownMenu(
                        expanded = menuOpen,
                        onDismissRequest = { menuOpen = false },
                        containerColor = colors.card,
                        tonalElevation = 0.dp,
                        shadowElevation = 0.dp,
                    ) {
                        DropdownMenuItem(
                            text = { Text(if (ko) "이름 변경" else "Rename") },
                            onClick = { menuOpen = false; onRequestRename() },
                        )
                        DropdownMenuItem(
                            text = { Text(if (ko) "위로 이동" else "Move up") },
                            enabled = index > 0,
                            onClick = { menuOpen = false; onMoveUp() },
                        )
                        DropdownMenuItem(
                            text = { Text(if (ko) "아래로 이동" else "Move down") },
                            enabled = index < totalGroups - 1,
                            onClick = { menuOpen = false; onMoveDown() },
                        )
                        HorizontalDivider(color = colors.divider)
                        DropdownMenuItem(
                            text = { Text(if (ko) "삭제" else "Delete", color = colors.danger) },
                            onClick = { menuOpen = false; onRequestDelete() },
                        )
                    }
                }
            }

            val rowsToShow = if (collapsed) urgentMembers else resolvedMembers
            if (rowsToShow.isNotEmpty()) {
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                rowsToShow.forEach { (member, card) ->
                    val memberTitle = card?.title?.takeIf { it.isNotBlank() } ?: if (ko) "제목 없는 스레드" else "Untitled thread"
                    val isRunning = card?.status == "running"
                    val stopping = member.threadId in stoppingThreadIds
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .clickable(role = Role.Button) { onOpenThread(member.threadId) },
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Text(
                                text = memberTitle,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = "${localizeRole(member.role, ko)} \u00b7 ${card?.status ?: "idle"}",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (boardOpen && isRunning) {
                            AutomationPillButton(
                                label = when {
                                    stopping -> if (ko) "중지 중…" else "Stopping…"
                                    else -> if (ko) "강제 중지" else "Force stop"
                                },
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                destructive = true,
                                enabled = !stopping,
                                onClick = { onRequestForceStop(member.threadId, memberTitle, member.machineId) },
                            )
                        }
                    }
                }
            } else if (!collapsed) {
                Text(
                    text = if (ko) "이 그룹에 스레드가 없습니다." else "No threads in this group.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun GroupTitleInputDialog(
    title: String,
    initialValue: String,
    confirmLabel: String,
    cancelLabel: String,
    placeholder: String,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    var text by remember(initialValue) { mutableStateOf(initialValue) }
    val trimmed = text.trim()
    val valid = trimmed.isNotEmpty() && trimmed.codePointCount(0, trimmed.length) <= ThreadGroupsWireCodec.MAX_TITLE_CHARS
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foreground,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = {
            OutlinedTextField(
                value = text,
                onValueChange = { next ->
                    if (next.codePointCount(0, next.length) <= ThreadGroupsWireCodec.MAX_TITLE_CHARS) text = next
                },
                label = { Text(placeholder) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        },
        confirmButton = {
            TextButton(
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                enabled = valid,
                onClick = { onConfirm(text.trim()) },
            ) { Text(confirmLabel, color = if (valid) colors.foreground else colors.foregroundMuted) }
        },
        dismissButton = {
            TextButton(
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                onClick = onDismiss,
            ) { Text(cancelLabel, color = colors.foregroundMuted) }
        },
    )
}

internal data class ThreadsListGroupsMountState(
    val controller: ThreadGroupsAndAttentionController,
    val groups: ThreadGroupsUiState,
    val attention: LiveAttentionUiState,
    val cards: List<ThreadGroupCardInfo>,
)

@Composable
internal fun rememberThreadsListGroupsMountState(
    coreClient: GoatCoreClient,
    environmentId: String?,
    allThreads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
): ThreadsListGroupsMountState? {
    val liveRpc = coreClient as? LiveViewHostRpc ?: return null
    val controllerScope = remember(liveRpc, environmentId) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    val controller = remember(liveRpc, environmentId, controllerScope) {
        ThreadGroupsAndAttentionController(
            rpc = liveRpc,
            environmentId = environmentId,
            scope = controllerScope,
        )
    }
    DisposableEffect(controller, controllerScope) {
        controller.start()
        onDispose {
            controller.stop()
            controllerScope.cancel()
        }
    }
    val groups by controller.groupsState.collectAsStateWithLifecycle()
    val attention by controller.attentionState.collectAsStateWithLifecycle()
    val cards = remember(allThreads, metadataByThreadId) {
        allThreads.asSequence()
            .filterNot { isSubagentExcludedFromThreadsList(metadataByThreadId[it.id]) }
            .map { thread ->
                val meta = metadataByThreadId[thread.id]
                val status = meta?.status
                ThreadGroupCardInfo(
                    threadId = thread.id,
                    machineId = thread.environmentId.ifBlank { null },
                    title = thread.title,
                    status = status?.name?.lowercase() ?: if (thread.isRunning) "running" else "idle",
                    needsYou = thread.needsAttention || status == ThreadListStatus.APPROVAL || status == ThreadListStatus.INPUT,
                    openPrCount = if (thread.pullRequestNumber != null) 1 else 0,
                )
            }
            .toList()
    }
    return ThreadsListGroupsMountState(controller, groups, attention, cards)
}

internal fun LazyListScope.threadsListAttentionAndGroupsHeader(
    mount: ThreadsListGroupsMountState?,
    defaultEnvironmentId: String,
    onOpenThreadByRef: (String, String) -> Unit,
) {
    if (mount == null) return
    val openThread: (String) -> Unit = { tid ->
        val card = mount.cards.firstOrNull { it.threadId == tid }
        val envId = card?.machineId ?: defaultEnvironmentId
        onOpenThreadByRef(envId, tid)
    }
    if (mount.attention.visibleEvents.isNotEmpty() || mount.attention.gap != null) {
        item(key = "threads-live-attention", contentType = ThreadsListItemContentType.LIVE_ATTENTION) {
            LiveAttentionStrip(
                state = mount.attention,
                onOpenThread = openThread,
                onDismissEvent = mount.controller::dismissAttentionEvent,
                onDismissGap = mount.controller::dismissAttentionGap,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }
    }
    if (mount.groups.groups.isNotEmpty()) {
        item(key = "threads-manual-groups", contentType = ThreadsListItemContentType.THREAD_GROUPS) {
            ThreadGroupsSection(
                state = mount.groups,
                cards = mount.cards,
                onOpenThread = openThread,
                onToggleCollapse = mount.controller::toggleCollapse,
                onToggleBoard = mount.controller::toggleBoard,
                onCreateGroup = { title -> mount.controller.createGroup(title) },
                onRenameGroup = mount.controller::renameGroup,
                onMoveGroup = mount.controller::moveGroup,
                onDeleteGroup = mount.controller::deleteGroup,
                onForceStop = { tid, machineId, ownerMachine ->
                    mount.controller.forceStopMember(tid, machineId, ownerMachine)
                },
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }
    }
}
