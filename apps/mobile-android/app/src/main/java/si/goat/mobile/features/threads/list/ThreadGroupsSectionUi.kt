package si.goat.mobile.features.threads.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.R
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.designsystem.l10n.appCopy

@Composable
internal fun rememberGroupsKorean(): Boolean {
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

private fun ThreadListStatus.groupLabel(): Int = when (this) {
    ThreadListStatus.APPROVAL -> R.string.b22_list_status_approval
    ThreadListStatus.INPUT -> R.string.b22_list_status_input
    ThreadListStatus.REQUEST -> R.string.b22_list_status_request
    ThreadListStatus.WORKING -> R.string.b22_list_status_working
    ThreadListStatus.WAITING -> R.string.b22_list_status_waiting
    ThreadListStatus.FAILED -> R.string.b22_list_status_failed
    ThreadListStatus.LIMITED -> R.string.b22_list_status_limited
    ThreadListStatus.READY -> R.string.b22_list_status_ready
}

/** Under the group's title: the 20 dp gutter, the chevron and its gap. */
private const val GROUP_MEMBER_START_DP = 44

private data class ForceStopTarget(
    val threadId: String,
    val title: String,
    val machineId: String,
    val ownerMachine: String,
)

/**
 * Phase 3A Manual Thread Groups section with collapsible sections, folded urgent rows,
 * inline Orchestration Board with confirmed Force Stop, and Rename / Move / Delete actions
 * (`U-P0-13`, mirroring Web `ThreadGroupSections.tsx` & RN `MobileThreadGroupsSection.tsx`).
 *
 * Draws nothing without a group. A new group starts from a thread's menu, as on web (`sectionMenu.ts:26-41`).
 *
 * [shownGroups] are the ones the list's filters leave; a move still names a place among all of [state]'s groups.
 */
@Composable
internal fun ThreadGroupsSection(
    state: ThreadGroupsUiState,
    cards: List<ThreadGroupCardInfo>,
    onOpenThread: (threadId: String) -> Unit,
    onToggleCollapse: (groupId: String) -> Unit,
    onToggleBoard: (groupId: String) -> Unit,
    onRenameGroup: (groupId: String, newTitle: String, expectedRevision: Long) -> Unit,
    onMoveGroup: (groupId: String, targetPosition: Int) -> Unit,
    onDeleteGroup: (groupId: String, expectedRevision: Long) -> Unit,
    onForceStop: (threadId: String, machineId: String, ownerMachine: String) -> Unit,
    modifier: Modifier = Modifier,
    onAddMember: ((groupId: String, member: ThreadGroupMemberInputSpec, expectedRevision: Long) -> Unit)? = null,
    onRemoveMember: ((groupId: String, member: ThreadGroupMemberRefSpec, expectedRevision: Long) -> Unit)? = null,
    shownGroups: List<ThreadGroupRecord> = state.groups,
    /** Names the machine when several have groups. */
    machineLabel: String? = null,
) {
    val tr = appCopy()
    if (shownGroups.isEmpty()) return
    val colors = GoatTheme.colors
    val ko = rememberGroupsKorean()
    var renamingGroup by remember { mutableStateOf<ThreadGroupRecord?>(null) }
    var deletingGroup by remember { mutableStateOf<ThreadGroupRecord?>(null) }
    var confirmForceStop by remember { mutableStateOf<ForceStopTarget?>(null) }

    var editingMembers by remember { mutableStateOf<ThreadGroupMemberEditTarget?>(null) }

    val cardLookup = remember(cards) { threadGroupCardLookup(cards) }

    Column(modifier = modifier.fillMaxWidth()) {
        GoatListSectionHeader(
            label = when {
                machineLabel != null -> stringResource(R.string.b22_list_groups_on_machine, machineLabel)
                ko -> "스레드 그룹"
                else -> tr("Thread groups")
            },
            modifier = Modifier.semantics { heading() },
        )

        if (state.errorMessage != null) {
            Text(
                text = state.errorMessage,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.padding(horizontal = 20.dp),
            )
        }

        shownGroups.forEachIndexed { index, group ->
            ThreadGroupCardSection(
                group = group,
                index = index,
                totalGroups = shownGroups.size,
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
                onMoveUp = { shownGroups.getOrNull(index - 1)?.let { onMoveGroup(group.groupId, state.groups.indexOf(it)) } },
                onMoveDown = { shownGroups.getOrNull(index + 1)?.let { onMoveGroup(group.groupId, state.groups.indexOf(it)) } },
                onRequestDelete = { deletingGroup = group },
                onRequestMemberEdit = if (onAddMember != null && onRemoveMember != null) {
                    { edit -> editingMembers = ThreadGroupMemberEditTarget(group.groupId, edit) }
                } else {
                    null
                },
                onRequestForceStop = { tid, title, mid ->
                    confirmForceStop = ForceStopTarget(tid, title, mid, group.ownerMachine)
                },
            )
        }
    }

    val memberTarget = editingMembers
    if (memberTarget != null && onAddMember != null && onRemoveMember != null) {
        ThreadGroupMemberPicker(
            target = memberTarget,
            groups = state.groups,
            cards = cards,
            onDismiss = { editingMembers = null },
            onAddMember = onAddMember,
            onRemoveMember = onRemoveMember,
        )
    }

    renamingGroup?.let { target ->
        GroupTitleInputDialog(
            title = if (ko) "그룹 이름 변경" else tr("Rename group"),
            initialValue = target.title.orEmpty(),
            confirmLabel = if (ko) "저장" else tr("Save"),
            cancelLabel = if (ko) "취소" else tr("Cancel"),
            placeholder = if (ko) "그룹 이름" else tr("Group title"),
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
            title = { Text(if (ko) "그룹 삭제" else tr("Delete group")) },
            text = {
                Text(
                    if (ko) "\"$label\" 그룹을 삭제할까요? 안의 스레드는 삭제되지 않습니다."
                    else tr("Delete group \"$label\"? Threads inside it are kept."),
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        deletingGroup = null
                        onDeleteGroup(target.groupId, target.revision)
                    },
                ) { Text(if (ko) "삭제" else tr("Delete"), color = colors.danger) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = { deletingGroup = null },
                ) { Text(if (ko) "취소" else tr("Cancel"), color = colors.foreground) }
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
            title = { Text(if (ko) "스레드를 강제 중지할까요?" else tr("Force stop thread?")) },
            text = {
                Text(
                    if (ko) "\"${target.title}\" 실행을 즉시 중지하고 대기열을 보류합니다."
                    else tr("Immediately stop \"${target.title}\" and hold its queue?"),
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        confirmForceStop = null
                        onForceStop(target.threadId, target.machineId, target.ownerMachine)
                    },
                ) { Text(if (ko) "강제 중지" else tr("Force stop"), color = colors.danger) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = { confirmForceStop = null },
                ) { Text(if (ko) "취소" else tr("Cancel"), color = colors.foreground) }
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
    onRequestMemberEdit: ((ThreadGroupMemberEdit) -> Unit)?,
    onRequestForceStop: (threadId: String, title: String, machineId: String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var menuOpen by remember { mutableStateOf(false) }
    val resolvedMembers = group.members.map { member ->
        val card = cardLookup["${member.machineId}:${member.threadId}"] ?: cardLookup[":${member.threadId}"]
        member to card
    }
    val runningCount = resolvedMembers.count { it.second?.isRunning == true }
    val openPrCount = resolvedMembers.sumOf { it.second?.openPrCount ?: 0 }
    val urgentMembers = resolvedMembers.filter { (_, card) -> card?.isRunning == true || card?.needsYou == true }
    val label = group.title?.takeIf { it.isNotBlank() } ?: if (ko) "스레드 그룹 (${group.members.size})" else tr("Thread group (${group.members.size})")
    val subtitleParts = buildList {
        add(if (ko) "스레드 ${group.members.size}개" else tr("${group.members.size} threads"))
        if (runningCount > 0) add(if (ko) "실행 중 $runningCount" else tr("$runningCount running"))
        if (openPrCount > 0) add("PR $openPrCount")
    }

    val foldState = stringResource(if (collapsed) R.string.settings_suite_collapsed else R.string.settings_suite_expanded)

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(modifier = Modifier.fillMaxWidth().padding(end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onToggleCollapse)
                    .semantics(mergeDescendants = true) { stateDescription = foldState }
                    .padding(start = 20.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                ThreadsFoldChevron(expanded = !collapsed)
                Column(Modifier.weight(1f)) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = subtitleParts.joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            TextButton(
                onClick = onToggleBoard,
                enabled = !busy,
                colors = ButtonDefaults.textButtonColors(
                    containerColor = if (boardOpen) colors.foreground else Color.Transparent,
                    contentColor = if (boardOpen) colors.screen else colors.foreground,
                ),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { selected = boardOpen },
            ) {
                Text(if (ko) "보드" else tr("Board"), style = MaterialTheme.typography.labelMedium)
            }
            Box {
                IconButton(onClick = { menuOpen = true }, enabled = !busy) {
                    Icon(
                        imageVector = Icons.Outlined.MoreVert,
                        contentDescription = if (ko) "그룹 메뉴" else tr("Group actions"),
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
                        text = { Text(if (ko) "이름 변경" else tr("Rename")) },
                        onClick = { menuOpen = false; onRequestRename() },
                    )
                    DropdownMenuItem(
                        text = { Text(if (ko) "위로 이동" else tr("Move up")) },
                        enabled = index > 0,
                        onClick = { menuOpen = false; onMoveUp() },
                    )
                    DropdownMenuItem(
                        text = { Text(if (ko) "아래로 이동" else tr("Move down")) },
                        enabled = index < totalGroups - 1,
                        onClick = { menuOpen = false; onMoveDown() },
                    )
                    if (onRequestMemberEdit != null) {
                        DropdownMenuItem(
                            text = { Text(if (ko) "스레드 추가…" else tr("Add thread…")) },
                            onClick = { menuOpen = false; onRequestMemberEdit(ThreadGroupMemberEdit.ADD) },
                        )
                        DropdownMenuItem(
                            text = { Text(if (ko) "스레드 제거…" else tr("Remove thread…")) },
                            enabled = group.members.isNotEmpty(),
                            onClick = { menuOpen = false; onRequestMemberEdit(ThreadGroupMemberEdit.REMOVE) },
                        )
                    }
                    HorizontalDivider(color = colors.divider)
                    DropdownMenuItem(
                        text = { Text(if (ko) "삭제" else tr("Delete"), color = colors.danger) },
                        onClick = { menuOpen = false; onRequestDelete() },
                    )
                }
            }
        }

        val rowsToShow = if (collapsed) urgentMembers else resolvedMembers
        rowsToShow.forEach { (member, card) ->
            val memberTitle = card?.title?.takeIf { it.isNotBlank() } ?: if (ko) "제목 없는 스레드" else tr("Untitled thread")
            val stopping = member.threadId in stoppingThreadIds
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { onOpenThread(card?.threadId ?: member.threadId) }
                    .padding(start = GROUP_MEMBER_START_DP.dp, end = 20.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(Modifier.weight(1f)) {
                    Text(
                        text = memberTitle,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = "${localizeRole(member.role, ko)} · ${stringResource((card?.status ?: ThreadListStatus.READY).groupLabel())}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (boardOpen && card?.canForceStop == true) {
                    AutomationPillButton(
                        label = when {
                            stopping -> if (ko) "중지 중…" else tr("Stopping…")
                            else -> if (ko) "강제 중지" else tr("Force stop")
                        },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        destructive = true,
                        enabled = !stopping,
                        onClick = { onRequestForceStop(member.threadId, memberTitle, member.machineId) },
                    )
                }
            }
        }
        if (!collapsed && resolvedMembers.isEmpty()) {
            Text(
                text = if (ko) "이 그룹에 스레드가 없습니다." else tr("No threads in this group."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(start = GROUP_MEMBER_START_DP.dp, end = 20.dp, bottom = 8.dp),
            )
        }
    }
}

@Composable
internal fun GroupTitleInputDialog(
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
