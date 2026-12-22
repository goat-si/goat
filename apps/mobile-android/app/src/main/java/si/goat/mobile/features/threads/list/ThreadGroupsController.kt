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
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

data class ThreadGroupsUiState(
    val groups: List<ThreadGroupRecord> = emptyList(),
    val live: Boolean = false,
    /** The host has sent its list, so an empty [groups] means that it has none. */
    val loaded: Boolean = false,
    val nextCursor: String? = null,
    val hasMore: Boolean = false,
    val collapsedGroupIds: Set<String> = emptySet(),
    val activeBoardGroupId: String? = null,
    val creatingGroup: Boolean = false,
    val busyGroupIds: Set<String> = emptySet(),
    val stoppingThreadIds: Set<String> = emptySet(),
    val errorMessage: String? = null,
)

/**
 * Phase 3A manual thread groups controller (`U-P0-13`, mirroring Web `features/orchestration/useThreadGroups.ts`).
 *
 * It also keeps the machine's bot attention feed open. The list draws nothing from it: as on web
 * (`notifications/coordinator.ts`), the events become notifications, which `PhoneAlertPoster.onAttention` posts from the
 * same frames. For a bot's failed or finished work a host may send no other alert, so the feed has to stay subscribed.
 *
 * [ThreadGroupsHub] keeps one for each connected machine. [stop] ends the subscriptions and keeps the state, and the
 * next [start] continues after the last attention event.
 */
internal class ThreadGroupsAndAttentionController(
    private val rpc: LiveViewHostRpc?,
    val environmentId: String?,
    private val scope: CoroutineScope,
    private val localeProvider: () -> Locale = { Locale.getDefault() },
    private val folds: ThreadGroupFolds = ThreadGroupFolds(),
) {
    private val _groupsState = MutableStateFlow(ThreadGroupsUiState(collapsedGroupIds = folds.groupIds))
    val groupsState: StateFlow<ThreadGroupsUiState> = _groupsState.asStateFlow()

    /** The last attention event the machine sent; the next subscription continues after it. */
    var lastAttentionSequence: Long? = null
        private set

    private var groupsSubId: String? = null
    private var attentionSubId: String? = null
    private var unregisterFrameBus: (() -> Unit)? = null

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun start() {
        val live = rpc ?: return
        val envTag = environmentId?.trim().orEmpty().ifEmpty { "default" }
        if (unregisterFrameBus == null) {
            val expectedEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
            unregisterFrameBus = HostLiveFeatureFrameBus.register { frameEnv, root ->
                if (expectedEnv == null || frameEnv == expectedEnv) {
                    onHostFrame(root)
                }
            }
        }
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
            val params = ThreadGroupsWireCodec.subscribeAttentionParams(lastAttentionSequence)
            attentionSubId = live.subscribeLiveViewTopicWithId(
                scopeId = "attention:$envTag",
                environmentId = environmentId,
                topic = "subscribe_attention",
                params = params,
            )
        }
    }

    fun stop() {
        unregisterFrameBus?.invoke()
        unregisterFrameBus = null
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
    }

    /**
     * Ingests `HostFrame::ThreadGroups` and `HostFrame::Attention` frames with strict `subId`
     * isolation and cursor-aware page merging (`cursor == null` replaces; `cursor != null` merges).
     */
    fun onHostFrame(root: JSONObject): Boolean {
        when (root.optString("type", "")) {
            "thread_groups" -> {
                val parsed = ThreadGroupsWireCodec.parseThreadGroupsFrame(root) ?: return false
                val expectedSub = groupsSubId
                if (expectedSub != null && parsed.subId != expectedSub) return false
                _groupsState.update { current ->
                    val merged = if (parsed.cursor == null) {
                        parsed.groups
                    } else {
                        val byId = LinkedHashMap<String, ThreadGroupRecord>()
                        current.groups.forEach { byId[it.groupId] = it }
                        parsed.groups.forEach { byId[it.groupId] = it }
                        byId.values.sortedWith(
                            compareBy<ThreadGroupRecord> { it.position }.thenBy { it.createdAt }.thenBy { it.groupId },
                        )
                    }
                    current.copy(
                        groups = merged,
                        nextCursor = parsed.nextCursor,
                        hasMore = parsed.hasMore,
                        live = true,
                        loaded = true,
                        errorMessage = null,
                    )
                }
                return true
            }
            "attention" -> {
                val parsed = ThreadGroupsWireCodec.parseAttentionCursor(root) ?: return false
                val expectedSub = attentionSubId
                if (expectedSub != null && parsed.subId != expectedSub) return false
                lastAttentionSequence = listOfNotNull(lastAttentionSequence, parsed.newestSequence).maxOrNull()
                return true
            }
            else -> return false
        }
    }

    fun toggleCollapse(groupId: String) {
        val folded = folds.toggle(groupId)
        _groupsState.update { it.copy(collapsedGroupIds = folded) }
    }

    fun toggleBoard(groupId: String) {
        _groupsState.update { current ->
            current.copy(activeBoardGroupId = if (current.activeBoardGroupId == groupId) null else groupId)
        }
    }

    fun clearError() = _groupsState.update { it.copy(errorMessage = null) }

    fun createGroup(
        title: String,
        projectId: String? = null,
        members: List<ThreadGroupMemberInputSpec> = emptyList(),
    ) {
        if (_groupsState.value.creatingGroup) return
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
        _groupsState.update { it.copy(creatingGroup = true, errorMessage = null) }
        dispatchOrchestration(busyKey = null, isCreate = true, params = params) { root ->
            val groupObj = root.optJSONObject("threadGroup") ?: root.optJSONObject("value")?.optJSONObject("threadGroup")
            val created = groupObj?.let(ThreadGroupsWireCodec::parseThreadGroup) ?: return@dispatchOrchestration
            _groupsState.update { current ->
                val merged = (current.groups.filterNot { it.groupId == created.groupId } + created)
                    .sortedWith(compareBy<ThreadGroupRecord> { it.position }.thenBy { it.createdAt }.thenBy { it.groupId })
                current.copy(groups = merged, errorMessage = null)
            }
            members.forEach { leaveOtherPersonGroups(created.groupId, it) }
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
        dispatchOrchestration(busyKey = groupId, isCreate = false, params = params, onSuccess = ::applyUpdatedGroup)
    }

    fun moveGroup(groupId: String, targetPosition: Int) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            position = targetPosition,
        ) ?: return
        dispatchOrchestration(busyKey = groupId, isCreate = false, params = params, onSuccess = ::applyUpdatedGroup)
    }

    /**
     * Adds a thread to a group and takes it out of the other groups a person made, as web does
     * (`apps/web/src/orchestration/sectionMenu.ts:45-86`). A group that an agent made keeps the thread.
     */
    fun addMember(groupId: String, member: ThreadGroupMemberInputSpec, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            expectedRevision = expectedRevision,
            addMembers = listOf(member),
        ) ?: return
        dispatchOrchestration(busyKey = groupId, isCreate = false, params = params) { root ->
            applyUpdatedGroup(root)
            leaveOtherPersonGroups(groupId, member)
        }
    }

    private fun leaveOtherPersonGroups(joinedGroupId: String, member: ThreadGroupMemberInputSpec) {
        val threadId = rawThreadIdOf(member.threadId)
        _groupsState.value.groups
            .filter { it.groupId != joinedGroupId && it.createdBy == "person" }
            .forEach { group ->
                val machineId = member.machineId ?: group.ownerMachine
                if (group.members.any { it.threadId == threadId && it.machineId == machineId }) {
                    removeMember(group.groupId, ThreadGroupMemberRefSpec(threadId, member.machineId), group.revision)
                }
            }
    }

    fun removeMember(groupId: String, member: ThreadGroupMemberRefSpec, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.updateGroupParams(
            groupId = groupId,
            expectedRevision = expectedRevision,
            removeMembers = listOf(member),
        ) ?: return
        dispatchOrchestration(busyKey = groupId, isCreate = false, params = params, onSuccess = ::applyUpdatedGroup)
    }

    fun deleteGroup(groupId: String, expectedRevision: Long?) {
        val params = ThreadGroupsWireCodec.deleteGroupParams(groupId, expectedRevision) ?: return
        dispatchOrchestration(busyKey = groupId, isCreate = false, params = params) { _ ->
            folds.forget(groupId)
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
        if (threadId in _groupsState.value.stoppingThreadIds) return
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
                        _groupsState.update { it.copy(errorMessage = null) }
                    }
                    is CoreValueResult.Failure -> {
                        _groupsState.update {
                            it.copy(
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
                        errorMessage = if (isKo()) "강제 중지에 실패했습니다." else "Could not force-stop thread.",
                    )
                }
            } finally {
                _groupsState.update { it.copy(stoppingThreadIds = it.stoppingThreadIds - threadId) }
            }
        }
    }

    private fun applyUpdatedGroup(root: JSONObject) {
        val groupObj = root.optJSONObject("threadGroup") ?: root.optJSONObject("value")?.optJSONObject("threadGroup")
        val updated = groupObj?.let(ThreadGroupsWireCodec::parseThreadGroup) ?: return
        _groupsState.update { current ->
            val existing = current.groups.firstOrNull { it.groupId == updated.groupId }
            if (existing != null && updated.revision < existing.revision) return@update current
            val merged = (current.groups.filterNot { it.groupId == updated.groupId } + updated)
                .sortedWith(compareBy<ThreadGroupRecord> { it.position }.thenBy { it.createdAt }.thenBy { it.groupId })
            current.copy(groups = merged, errorMessage = null)
        }
    }

    private fun dispatchOrchestration(
        busyKey: String?,
        isCreate: Boolean,
        params: JSONObject,
        onSuccess: (JSONObject) -> Unit,
    ) {
        val live = rpc ?: run {
            if (isCreate) _groupsState.update { it.copy(creatingGroup = false) }
            return
        }
        if (busyKey != null) {
            if (busyKey in _groupsState.value.busyGroupIds) return
            _groupsState.update { it.copy(busyGroupIds = it.busyGroupIds + busyKey, errorMessage = null) }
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
                        val json = runCatching { JSONObject(res.value) }.getOrNull()
                        if (json == null) {
                            _groupsState.update {
                                it.copy(
                                    errorMessage = if (isKo()) "스레드 그룹 응답을 파싱하지 못했습니다." else "Malformed thread group response.",
                                )
                            }
                            return@launch
                        }
                        onSuccess(json)
                    }
                    is CoreValueResult.Failure -> {
                        _groupsState.update {
                            it.copy(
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
                _groupsState.update {
                    it.copy(
                        errorMessage = if (isKo()) "스레드 그룹을 변경하지 못했습니다." else "Could not update thread group.",
                    )
                }
            } finally {
                _groupsState.update { current ->
                    current.copy(
                        creatingGroup = if (isCreate) false else current.creatingGroup,
                        busyGroupIds = if (busyKey != null) current.busyGroupIds - busyKey else current.busyGroupIds,
                    )
                }
            }
        }
    }
}
