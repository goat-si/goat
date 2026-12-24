package si.goat.mobile.features.threads.list

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Web `groupHoldsCard` (`apps/web/src/features/orchestration/sections.ts:19-22`). A group names a member by the
 * host's own thread id and machine id, while a phone card id also carries its environment.
 */
internal fun ThreadGroupRecord.memberOf(card: ThreadGroupCardInfo): ThreadGroupMember? {
    val machineId = card.wireMachineId ?: ownerMachine
    val threadId = rawThreadIdOf(card.threadId)
    return members.firstOrNull { it.threadId == threadId && it.machineId == machineId }
}

/** Index from a group member to its card, by the ids the host uses and by the ids the phone uses. */
internal fun threadGroupCardLookup(cards: List<ThreadGroupCardInfo>): Map<String, ThreadGroupCardInfo> = buildMap {
    cards.forEach { card ->
        put("${card.machineId.orEmpty()}:${card.threadId}", card)
        put(":${card.threadId}", card)
        val threadId = rawThreadIdOf(card.threadId)
        if (card.wireMachineId != null) {
            put("${card.wireMachineId}:$threadId", card)
        } else {
            put(":$threadId", card)
        }
    }
}

internal enum class ThreadGroupMemberEdit { ADD, REMOVE }

internal data class ThreadGroupMemberEditTarget(val groupId: String, val edit: ThreadGroupMemberEdit)

/** Picks a thread to add to a group, or a member to take out of it. The group is read again when a row is picked. */
@Composable
internal fun ThreadGroupMemberPicker(
    target: ThreadGroupMemberEditTarget,
    groups: List<ThreadGroupRecord>,
    cards: List<ThreadGroupCardInfo>,
    onDismiss: () -> Unit,
    onAddMember: (groupId: String, member: ThreadGroupMemberInputSpec, expectedRevision: Long) -> Unit,
    onRemoveMember: (groupId: String, member: ThreadGroupMemberRefSpec, expectedRevision: Long) -> Unit,
) {
    val tr = appCopy()
    val group = groups.firstOrNull { it.groupId == target.groupId } ?: return
    val ko = rememberGroupsKorean()
    val detail = group.title ?: if (ko) "스레드 그룹" else tr("Thread group")
    when (target.edit) {
        ThreadGroupMemberEdit.ADD -> {
            val candidates = remember(cards, group) { cards.filter { it.canJoinGroup && group.memberOf(it) == null } }
            ThreadPickerDialog(
                title = if (ko) "그룹에 스레드 추가" else tr("Add thread to group"),
                detail = detail,
                options = candidates.map { ThreadPickerOption(it.threadId, it.title.orEmpty()) },
                emptyText = if (ko) "추가할 수 있는 스레드가 없습니다." else tr("No threads to add."),
                onDismiss = onDismiss,
                onPick = { id ->
                    onDismiss()
                    candidates.firstOrNull { it.threadId == id }?.let { card ->
                        onAddMember(group.groupId, ThreadGroupMemberInputSpec(card.threadId, card.wireMachineId), group.revision)
                    }
                },
            )
        }
        ThreadGroupMemberEdit.REMOVE -> {
            val lookup = remember(cards) { threadGroupCardLookup(cards) }
            ThreadPickerDialog(
                title = if (ko) "그룹에서 스레드 제거" else tr("Remove thread from group"),
                detail = detail,
                options = group.members.map { member ->
                    val card = lookup["${member.machineId}:${member.threadId}"] ?: lookup[":${member.threadId}"]
                    ThreadPickerOption(member.pickerId, card?.title.orEmpty())
                },
                emptyText = if (ko) "이 그룹에 스레드가 없습니다." else tr("No threads in this group."),
                onDismiss = onDismiss,
                onPick = { id ->
                    onDismiss()
                    group.members.firstOrNull { it.pickerId == id }?.let { member ->
                        onRemoveMember(group.groupId, ThreadGroupMemberRefSpec(member.threadId, member.machineId), group.revision)
                    }
                },
            )
        }
    }
}

private val ThreadGroupMember.pickerId: String get() = "$machineId::$threadId"
