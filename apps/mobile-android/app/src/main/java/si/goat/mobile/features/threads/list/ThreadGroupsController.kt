package si.goat.mobile.features.threads.list

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.Locale
import java.util.UUID
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

data class ThreadGroupsUiState(
    val groups: List<ThreadGroupRecord> = emptyList(),
    val live: Boolean = false,
    val collapsedGroupIds: Set<String> = emptySet(),
    val activeBoardGroupId: String? = null,
    val busyGroupIds: Set<String> = emptySet(),
    val stoppingThreadIds: Set<String> = emptySet(),
    val errorMessage: String? = null,
)

data class LiveAttentionUiState(
    val events: List<ChannelAttentionEventRecord> = emptyList(),
    val dismissedEventIds: Set<String> = emptySet(),
    val lastSequence: Long? = null,
    val gap: AttentionGapNotice? = null,
    val live: Boolean = false,
) {
    val visibleEvents: List<ChannelAttentionEventRecord>
        get() = events.filterNot { it.eventId in dismissedEventIds }
}

/**
 * Phase 3A manual thread groups & live attention subscription/mutation controller (`U-P0-13`,
 * mirroring Web `features/orchestration/useThreadGroups.ts` & `useBoardAttention.ts`).
 *
 * Mount point note (strict zero-overlap):
 * - Host frame ingress (`thread_groups` & `attention` HostFrames) forwards into [onHostFrame] from
 *   `core/rpc/LiveGoatCoreClientFrames.kt` (owned by sibling frame-bus lane).
 * - UI surfaces [ThreadGroupsSection] and [LiveAttentionStrip] mount inside the Threads list
 *   container (`ThreadsListV2Partition.kt` / `ThreadsListScreen.kt`, outside AND-20-19F ownership).
 */
internal class ThreadGroupsAndAttentionController(
    private val rpc: LiveViewHostRpc?,
    private val environmentId: String?,
    private val scope: CoroutineScope,
    private val localeProvider: () -> Locale = { Locale.getDefault() },
) {
    private val _groupsState = MutableStateFlow(ThreadGroupsUiState())
    val groupsState: StateFlow<ThreadGroupsUiState> = _groupsState.asStateFlow()

    private val _attentionState = MutableStateFlow(LiveAttentionUiState())
    val attentionState: StateFlow<LiveAttentionUiState> = _attentionState.asStateFlow()

    private var groupsSubId: String? = null
    private var attentionSubId: String? = null

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun start() {
        val live = rpc ?: return
        val envTag = environmentId?.trim().orEmpty().ifEmpty { "default" }
        if (groupsSubId == null) {
            groupsSubId = live.subscribeLiveViewTopicWithId(
                scopeId = "thread-groups:$envTag",
                environmentId = environmentId,
                topic = "subscribe_thread_groups",
                params = null,
            )
            if (groupsSubId != null) {
                _groupsState.update { it.copy(live = true) }
            }
        }
        if (attentionSubId == null) {
            val params = ThreadGroupsWireCodec.subscribeAttentionParams(_attentionState.value.lastSequence)
            attentionSubId = live.subscribeLiveViewTopicWithId(
                scopeId = "attention:$envTag",
                environmentId = environmentId,
                topic = "subscribe_attention",
                params = params,
            )
            if (attentionSubId != null) {
                _attentionState.update { it.copy(live = true) }
            }
        }
    }

    fun stop() {
        val live = rpc ?: return
        groupsSubId?.let { id ->
            live.unsubscribeLiveViewTopic(environmentId, id)
            groupsSubId = null
        }
        attentionSubId?.let { id ->
            live.unsubscribeLiveViewTopic(environmentId, id)
            attentionSubId = null
        }
        _groupsState.update { it.copy(live = false) }
        _attentionState.update { it.copy(live = false) }
    }

    /** Ingests `HostFrame::ThreadGroups` and `HostFrame::Attention` frames from the host frame bus. */
    fun onHostFrame(root: JSONObject): Boolean {
        when (root.optString("type", "")) {
            "thread_groups" -> {
                val parsed = ThreadGroupsWireCodec.parseThreadGroupsFrame(root) ?: return false
                _groupsState.update { it.copy(groups = parsed.groups, live = true, errorMessage = null) }
                return true
            }
            "attention" -> {
                val parsed = ThreadGroupsWireCodec.parseAttentionFrame(root) ?: return false
                _attentionState.update { current ->
                    val mergedById = LinkedHashMap<String, ChannelAttentionEventRecord>()
                    current.events.forEach { mergedById[it.eventId] = it }
                    parsed.events.forEach { mergedById[it.eventId] = it }
                    val ordered = mergedById.values
                        .sortedWith(compareByDescending<ChannelAttentionEventRecord> { it.sequence }.thenByDescending { it.occurredAt })
                        .take(MAX_ATTENTION_EVENTS)
                    val maxSeq = ordered.maxOfOrNull { it.sequence } ?: current.lastSequence
                    current.copy(
                        events = ordered,
                        lastSequence = maxSeq,
                        gap = parsed.gap ?: current.gap,
                        live = true,
                    )
                }
                return true
            }
            else -> return false
        }
    }

    fun toggleCollapse(groupId: String) {
        _groupsState.update { current ->
            val next = if (groupId in current.collapsedGroupIds) {
                current.collapsedGroupIds - groupId
            } else {
                current.collapsedGroupIds + groupId
            }
            current.copy(collapsedGroupIds = next)
        }
    }

    fun toggleBoard(groupId: String) {
        _groupsState.update { current ->
            current.copy(activeBoardGroupId = if (current.activeBoardGroupId == groupId) null else groupId)
        }
    }

    fun dismissAttentionEvent(eventId: String) {
        _attentionState.update { it.copy(dismissedEventIds = it.dismissedEventIds + eventId) }
    }

    fun clearError() = _groupsState.update { it.copy(errorMessage = null) }

    fun createGroup(
        title: String,
        projectId: String? = null,
        members: List<ThreadGroupMemberInputSpec> = emptyList(),
    ) {
        val params = ThreadGroupsWireCodec.createGroupParams(
            title = title,
            projectId = projectId,
            members = members,
            rollbackOnEmpty = false,
        ) ?: run {
            _groupsState.update {
                it.copy(errorMessage = if (isKo()) "유효한 그룹 이름을 입력하세요." else "Enter a valid group title.")
            }
            return
        }
        dispatchOrchestration(busyKey = null, params = params) { root ->
            val groupObj = root.optJSONObject("threadGroup") ?: root.optJSONObject("value")?.optJSONObject("threadGroup")
            val created = groupObj?.let(ThreadGroupsWireCodec::parseThreadGroup) ?: return@dispatchOrchestration
            _groupsState.update { current ->
                val merged = (current.groups.filterNot { it.groupId == created.groupId } + created)
                    .sortedWith(compareBy<ThreadGroupRecord> { it.position }.thenBy { it.createdAt })
                current.copy(groups = merged, errorMessage = null)
            }
        }
    }

    fun renameGroup(groupId: String, newTitle: String, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            expectedRevision = expectedRevision,
            title = newTitle,
        ) ?: run {
            _groupsState.update {
                it.copy(errorMessage = if (isKo()) "그룹 이름이 너무 길거나 잘못되었습니다." else "Group title is invalid.")
            }
            return
        }
        dispatchOrchestration(busyKey = groupId, params = params, onSuccess = ::applyUpdatedGroup)
    }

    fun moveGroup(groupId: String, targetPosition: Int) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            position = targetPosition,
        ) ?: return
        dispatchOrchestration(busyKey = groupId, params = params, onSuccess = ::applyUpdatedGroup)
    }

    fun addMember(groupId: String, member: ThreadGroupMemberInputSpec, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            expectedRevision = expectedRevision,
            addMembers = listOf(member),
        ) ?: return
        dispatchOrchestration(busyKey = groupId, params = params, onSuccess = ::applyUpdatedGroup)
    }

    fun removeMember(groupId: String, member: ThreadGroupMemberRefSpec, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            expectedRevision = expectedRevision,
            removeMembers = listOf(member),
        ) ?: return
        dispatchOrchestration(busyKey = groupId, params = params, onSuccess = ::applyUpdatedGroup)
    }

    fun deleteGroup(groupId: String, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.deleteGroupParams(groupId, expectedRevision) ?: return
        dispatchOrchestration(busyKey = groupId, params = params) { _ ->
            _groupsState.update { current ->
                current.copy(
                    groups = current.groups.filterNot { it.groupId == groupId },
                    activeBoardGroupId = if (current.activeBoardGroupId == groupId) null else current.activeBoardGroupId,
                    errorMessage = null,
                )
            }
        }
    }

    fun forceStopMember(
        threadId: String,
        machineId: String?,
        ownerMachine: String,
        runId: String? = null,
        reason: String = "Stopped from Android Orchestration Board",
    ) {
        val live = rpc ?: return
        val remoteHost = machineId?.trim()?.takeIf { it.isNotEmpty() && it != ownerMachine }
        val params = ThreadGroupsWireCodec.forceStopParams(
            threadId = threadId,
            host = remoteHost,
            runId = runId,
            reason = reason,
        ) ?: return
        _groupsState.update { it.copy(stoppingThreadIds = it.stoppingThreadIds + threadId, errorMessage = null) }
        scope.launch {
            try {
                when (val res = live.performLiveViewRpc(environmentId, "orchestration_change", params, "crq-${UUID.randomUUID()}")) {
                    is CoreValueResult.Success -> {
                        _groupsState.update { it.copy(stoppingThreadIds = it.stoppingThreadIds - threadId, errorMessage = null) }
                    }
                    is CoreValueResult.Failure -> {
                        _groupsState.update {
                            it.copy(
                                stoppingThreadIds = it.stoppingThreadIds - threadId,
                                errorMessage = res.message.ifBlank {
                                    if (isKo()) "강제 중지에 실패했습니다." else "Could not force-stop thread."
                                },
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _groupsState.update {
                    it.copy(
                        stoppingThreadIds = it.stoppingThreadIds - threadId,
                        errorMessage = if (isKo()) "강제 중지에 실패했습니다." else "Could not force-stop thread.",
                    )
                }
            }
        }
    }

    private fun applyUpdatedGroup(root: JSONObject) {
        val groupObj = root.optJSONObject("threadGroup") ?: root.optJSONObject("value")?.optJSONObject("threadGroup")
        val updated = groupObj?.let(ThreadGroupsWireCodec::parseThreadGroup) ?: return
        _groupsState.update { current ->
            val merged = (current.groups.filterNot { it.groupId == updated.groupId } + updated)
                .sortedWith(compareBy<ThreadGroupRecord> { it.position }.thenBy { it.createdAt })
            current.copy(groups = merged, errorMessage = null)
        }
    }

    private fun dispatchOrchestration(
        busyKey: String?,
        params: JSONObject,
        onSuccess: (JSONObject) -> Unit,
    ) {
        val live = rpc ?: return
        if (busyKey != null) {
            _groupsState.update { it.copy(busyGroupIds = it.busyGroupIds + busyKey, errorMessage = null) }
        } else {
            _groupsState.update { it.copy(errorMessage = null) }
        }
        scope.launch {
            try {
                val res = live.performLiveViewRpc(
                    environmentId = environmentId,
                    method = "orchestration_change",
                    params = params,
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
                when (res) {
                    is CoreValueResult.Success -> {
                        val json = runCatching { JSONObject(res.value) }.getOrElse { JSONObject() }
                        onSuccess(json)
                        if (busyKey != null) {
                            _groupsState.update { it.copy(busyGroupIds = it.busyGroupIds - busyKey) }
                        }
                    }
                    is CoreValueResult.Failure -> {
                        _groupsState.update { current ->
                            current.copy(
                                busyGroupIds = if (busyKey != null) current.busyGroupIds - busyKey else current.busyGroupIds,
                                errorMessage = res.message.ifBlank {
                                    if (isKo()) "스레드 그룹을 변경하지 못했습니다." else "Could not update thread group."
                                },
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _groupsState.update { current ->
                    current.copy(
                        busyGroupIds = if (busyKey != null) current.busyGroupIds - busyKey else current.busyGroupIds,
                        errorMessage = if (isKo()) "스레드 그룹을 변경하지 못했습니다." else "Could not update thread group.",
                    )
                }
            }
        }
    }

    companion object {
        private const val MAX_ATTENTION_EVENTS = 100
    }
}
