package si.goat.mobile.features.threads.list

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.ThreadListStatus

/** Open enum matching Rust `ThreadGroupRole` (`crates/goat2-contracts/src/thread_group.rs:50-56`). */
enum class ThreadGroupRole(val wireValue: String) {
    PARENT("parent"),
    CHILD("child"),
    MEMBER("member"),
    UNKNOWN("unknown");

    companion object {
        fun fromWire(raw: String?): ThreadGroupRole = when (raw?.trim()?.lowercase()) {
            "parent" -> PARENT
            "child" -> CHILD
            "member" -> MEMBER
            else -> UNKNOWN
        }
    }
}

data class ThreadGroupMember(
    val machineId: String,
    val threadId: String,
    val role: ThreadGroupRole,
)

data class ThreadGroupMemberInputSpec(
    val threadId: String,
    val machineId: String? = null,
    val role: ThreadGroupRole? = null,
)

data class ThreadGroupMemberRefSpec(
    val threadId: String,
    val machineId: String? = null,
)

data class ThreadGroupRecord(
    val groupId: String,
    val title: String?,
    val ownerMachine: String,
    val projectId: String?,
    val members: List<ThreadGroupMember>,
    val createdBy: String,
    val rollbackOnEmpty: Boolean,
    val position: Int,
    val revision: Long,
    val createdAt: String,
    val updatedAt: String,
)

data class ThreadGroupCardInfo(
    val threadId: String,
    val machineId: String?,
    val title: String?,
    val status: ThreadListStatus,
    val needsYou: Boolean = false,
    val openPrCount: Int = 0,
    /** The machine id the groups' host uses for this thread; null when the thread is on that host itself. */
    val wireMachineId: String? = null,
    val canJoinGroup: Boolean = false,
    /** The thread has a run of its own to stop. One that only waits for its subagents has none. */
    val canForceStop: Boolean = status == ThreadListStatus.WORKING,
) {
    /** Work goes on, also while the run is held or waits for its subagents (iOS `ThreadGroupsModels.swift:253`). */
    val isRunning: Boolean get() = status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING

    /** The groups' machine has this thread: it runs there, or on a machine it relays. */
    fun isKnownTo(environmentId: String): Boolean = machineId == environmentId || wireMachineId != null
}

data class ThreadGroupsFramePayload(
    val subId: String,
    val groups: List<ThreadGroupRecord>,
    val cursor: String? = null,
    val nextCursor: String? = null,
    val hasMore: Boolean = false,
)

/** How far an `attention` frame got: the newest event it holds or, for events the host dropped, the end of the gap. */
data class AttentionFrameCursor(
    val subId: String,
    val newestSequence: Long?,
)

/**
 * Pure closed-schema JSON builders & parsers matching `crates/goat2-contracts/src/thread_group.rs`,
 * `attention.rs`, and `cursors.rs` for `subscribe_thread_groups`, `orchestration_change`, and
 * `subscribe_attention` (`U-P0-13`, `phone_policy.rs:226,228,303`).
 */
object ThreadGroupsWireCodec {
    const val MAX_TITLE_CHARS = 120
    const val MAX_MEMBERS = 256
    const val MAX_FORCE_STOP_REASON_CHARS = 500
    private val MACHINE_ID_REGEX = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
    private const val MAX_ID_LEN = 256
    private const val MAX_SAFE_WIRE_INT = 9_007_199_254_740_991L

    private fun hasDisallowedControl(text: String): Boolean =
        text.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }

    private fun validId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_ID_LEN) return null
        if (trimmed.any { it.isISOControl() || it.isWhitespace() || it == '\u2028' || it == '\u2029' }) return null
        return trimmed
    }

    /** Matches Rust `is_valid_thread_group_machine_id` (`crates/goat2-contracts/src/thread_group.rs:459-466`). */
    fun validMachineId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        return if (MACHINE_ID_REGEX.matches(trimmed)) trimmed else null
    }

    private fun codePoints(text: String): Int = text.codePointCount(0, text.length)

    private fun rawThreadId(raw: String?): String? =
        validId(raw?.let { HostScopedThreadId.parse(it).threadId })

    fun subscribeAttentionParams(afterSequence: Long? = null): JSONObject? {
        if (afterSequence != null && (afterSequence < 0L || afterSequence > MAX_SAFE_WIRE_INT)) return null
        return JSONObject().apply { afterSequence?.let { put("afterSequence", it) } }
    }

    fun createGroupParams(
        title: String? = null,
        projectId: String? = null,
        members: List<ThreadGroupMemberInputSpec> = emptyList(),
        rollbackOnEmpty: Boolean? = false,
        clientRequestId: String? = null,
    ): JSONObject? {
        val cleanTitle = title?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanTitle != null && (codePoints(cleanTitle) > MAX_TITLE_CHARS || hasDisallowedControl(cleanTitle))) return null
        val cleanProject = if (projectId != null) (validId(projectId) ?: return null) else null
        if (members.size > MAX_MEMBERS) return null
        val memberArr = JSONArray()
        for (m in members) {
            val tid = rawThreadId(m.threadId) ?: return null
            val mid = if (m.machineId != null) (validMachineId(m.machineId) ?: return null) else null
            memberArr.put(
                JSONObject().put("threadId", tid).apply {
                    mid?.let { put("machineId", it) }
                    m.role?.takeUnless { it == ThreadGroupRole.UNKNOWN }?.let { put("role", it.wireValue) }
                },
            )
        }
        val input = JSONObject().apply {
            cleanTitle?.let { put("title", it) }
            cleanProject?.let { put("projectId", it) }
            if (memberArr.length() > 0) put("members", memberArr)
            rollbackOnEmpty?.let { put("rollbackOnEmpty", it) }
            clientRequestId?.let { validId(it)?.let { id -> put("clientRequestId", id) } }
        }
        return JSONObject().put("request", JSONObject().put("op", "create_group").put("input", input))
    }

    fun updateGroupParams(
        groupId: String,
        expectedRevision: Long? = null,
        title: String? = null,
        addMembers: List<ThreadGroupMemberInputSpec> = emptyList(),
        removeMembers: List<ThreadGroupMemberRefSpec> = emptyList(),
        position: Int? = null,
        rollbackOnEmpty: Boolean? = null,
    ): JSONObject? {
        val gid = validId(groupId) ?: return null
        if (expectedRevision != null && (expectedRevision < 0L || expectedRevision > MAX_SAFE_WIRE_INT)) return null
        if (title != null && (codePoints(title.trim()) > MAX_TITLE_CHARS || hasDisallowedControl(title))) return null
        if (position != null && position < 0) return null
        if (addMembers.size > MAX_MEMBERS || removeMembers.size > MAX_MEMBERS) return null

        val addArr = JSONArray()
        for (m in addMembers) {
            val tid = rawThreadId(m.threadId) ?: return null
            val mid = if (m.machineId != null) (validMachineId(m.machineId) ?: return null) else null
            addArr.put(
                JSONObject().put("threadId", tid).apply {
                    mid?.let { put("machineId", it) }
                    m.role?.takeUnless { it == ThreadGroupRole.UNKNOWN }?.let { put("role", it.wireValue) }
                },
            )
        }
        val removeArr = JSONArray()
        for (r in removeMembers) {
            val tid = rawThreadId(r.threadId) ?: return null
            val mid = if (r.machineId != null) (validMachineId(r.machineId) ?: return null) else null
            removeArr.put(JSONObject().put("threadId", tid).apply { mid?.let { put("machineId", it) } })
        }

        val input = JSONObject().put("groupId", gid).apply {
            expectedRevision?.let { put("expectedRevision", it) }
            title?.let { put("title", it.trim()) }
            if (addArr.length() > 0) put("addMembers", addArr)
            if (removeArr.length() > 0) put("removeMembers", removeArr)
            position?.let { put("position", it) }
            rollbackOnEmpty?.let { put("rollbackOnEmpty", it) }
        }
        return JSONObject().put("request", JSONObject().put("op", "update_group").put("input", input))
    }

    fun deleteGroupParams(groupId: String, expectedRevision: Long? = null): JSONObject? {
        val gid = validId(groupId) ?: return null
        if (expectedRevision != null && (expectedRevision < 0L || expectedRevision > MAX_SAFE_WIRE_INT)) return null
        val input = JSONObject().put("groupId", gid).apply {
            expectedRevision?.let { put("expectedRevision", it) }
        }
        return JSONObject().put("request", JSONObject().put("op", "delete_group").put("input", input))
    }

    fun forceStopParams(
        threadId: String,
        host: String? = null,
        runId: String? = null,
        reason: String? = null,
    ): JSONObject? {
        val tid = rawThreadId(threadId) ?: return null
        val cleanHost = if (host != null) (validMachineId(host) ?: return null) else null
        val cleanRun = if (runId != null) (validId(runId) ?: return null) else null
        val cleanReason = reason?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanReason != null && (codePoints(cleanReason) > MAX_FORCE_STOP_REASON_CHARS || hasDisallowedControl(cleanReason))) {
            return null
        }
        val input = JSONObject().put("threadId", tid).apply {
            cleanHost?.let { put("host", it) }
            cleanRun?.let { put("runId", it) }
            cleanReason?.let { put("reason", it) }
        }
        return JSONObject().put("request", JSONObject().put("op", "force_stop").put("input", input))
    }

    fun parseThreadGroup(obj: JSONObject): ThreadGroupRecord? {
        val gid = validId(obj.optStringOrNull("groupId")) ?: return null
        val ownerMachine = obj.optStringOrNull("ownerMachine")?.trim().orEmpty().ifEmpty { "local" }
        val membersArr = obj.optJSONArray("members") ?: JSONArray()
        val members = buildList(membersArr.length()) {
            for (i in 0 until membersArr.length()) {
                val m = membersArr.optJSONObject(i) ?: continue
                val tid = m.optStringOrNull("threadId")?.trim()?.takeIf { it.isNotEmpty() } ?: continue
                val mid = m.optStringOrNull("machineId")?.trim().orEmpty().ifEmpty { ownerMachine }
                add(ThreadGroupMember(mid, tid, ThreadGroupRole.fromWire(m.optStringOrNull("role"))))
            }
        }
        return ThreadGroupRecord(
            groupId = gid,
            title = obj.optStringOrNull("title")?.trim()?.takeIf { it.isNotEmpty() },
            ownerMachine = ownerMachine,
            projectId = obj.optStringOrNull("projectId")?.trim()?.takeIf { it.isNotEmpty() },
            members = members,
            createdBy = obj.optStringOrNull("createdBy").orEmpty().ifEmpty { "person" },
            rollbackOnEmpty = obj.optBoolean("rollbackOnEmpty", false),
            position = obj.optInt("position", 0),
            revision = obj.optLong("revision", 0L),
            createdAt = obj.optStringOrNull("createdAt").orEmpty(),
            updatedAt = obj.optStringOrNull("updatedAt").orEmpty(),
        )
    }

    fun parseThreadGroupsFrame(root: JSONObject): ThreadGroupsFramePayload? {
        if (root.optString("type", "") != "thread_groups") return null
        val subId = root.optStringOrNull("subId").orEmpty()
        val arr = root.optJSONArray("groups") ?: JSONArray()
        val groups = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let(::parseThreadGroup)?.let(::add)
            }
        }.sortedWith(compareBy<ThreadGroupRecord> { it.position }.thenBy { it.createdAt }.thenBy { it.groupId })
        return ThreadGroupsFramePayload(
            subId = subId,
            groups = groups,
            cursor = root.optStringOrNull("cursor"),
            nextCursor = root.optStringOrNull("nextCursor"),
            hasMore = root.optBoolean("hasMore", false),
        )
    }

    /** Matches Rust `AttentionGap` (`crates/goat2-contracts/src/subscribe/cursors.rs:387-397`); a broken gap fails the frame. */
    fun parseAttentionCursor(root: JSONObject): AttentionFrameCursor? {
        if (root.optString("type", "") != "attention") return null
        val events = root.optJSONArray("events") ?: JSONArray()
        val sequences = (0 until events.length()).mapNotNullTo(ArrayList()) { index ->
            events.optJSONObject(index)?.optLong("sequence", -1L)?.takeIf { it in 0L..MAX_SAFE_WIRE_INT }
        }
        if (root.has("gap") && !root.isNull("gap")) {
            val gap = root.optJSONObject("gap") ?: return null
            val from = gap.optLong("from", -1L)
            val to = gap.optLong("to", -1L)
            if (from < 0L || to !in from..MAX_SAFE_WIRE_INT) return null
            sequences += to
        }
        return AttentionFrameCursor(root.optStringOrNull("subId").orEmpty(), sequences.maxOrNull())
    }

    private fun JSONObject.optStringOrNull(key: String): String? =
        if (has(key) && !isNull(key)) optString(key, "").takeIf { it.isNotEmpty() } else null
}
