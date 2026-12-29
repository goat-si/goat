package si.goat.mobile.features.threads.board

import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText

enum class BoardEventKind {
    INSTRUCTION,
    ASK,
    ANSWER,
    PROGRESS,
    DONE,
    BLOCKED,
    EMERGENCY,
    DECISION_REF,
    SYSTEM,
    OTHER,
}

sealed interface BoardAuthor {
    data object Person : BoardAuthor
    data class Member(val memberId: String) : BoardAuthor
    data object System : BoardAuthor
}

data class BoardEvent(
    val seq: Long,
    val eventId: String,
    val author: BoardAuthor,
    val kind: BoardEventKind,
    val text: String,
    val urgent: Boolean = false,
    val rootEventId: String = eventId,
    val replyTo: String? = null,
    val channel: String? = null,
    val createdAtMs: Long = 0,
    /** Where untrusted text came from (Rust BoardProvenance::UntrustedData, RN board-core.ts:132); null when trusted. */
    val untrustedSource: String? = null,
) {
    /** RN MobileBoardTimeline.tsx:96: the post carries the "External content" mark. */
    val isExternalContent: Boolean get() = untrustedSource != null
}

enum class BoardReceiptState {
    POSTED,
    QUEUED,
    ACCEPTED,
    READ,
    RESOLVED,
}

enum class BoardAttentionKind {
    EMERGENCY,
    BLOCKED,
    URGENT,
    ASK,
}

/**
 * Person posts never need the person. Emergency, then blocked (even when urgent),
 * then system (never), then any other urgent kind, then ask. Matches board scope.rs.
 */
fun boardAttentionKind(event: BoardEvent): BoardAttentionKind? {
    if (event.author == BoardAuthor.Person) return null
    return when (event.kind) {
        BoardEventKind.EMERGENCY -> BoardAttentionKind.EMERGENCY
        BoardEventKind.BLOCKED -> BoardAttentionKind.BLOCKED
        BoardEventKind.SYSTEM -> null
        else -> if (event.urgent) BoardAttentionKind.URGENT else if (event.kind == BoardEventKind.ASK) {
            BoardAttentionKind.ASK
        } else {
            null
        }
    }
}

fun advanceBoardReceipt(current: BoardReceiptState?, next: BoardReceiptState): BoardReceiptState {
    if (current == null || next.ordinal >= current.ordinal) return next
    return current
}

data class BoardAttentionEntry(
    val eventId: String,
    val seq: Long,
    val kind: BoardAttentionKind,
    val author: BoardAuthor,
    val text: String,
)

data class BoardAttentionItem(
    val rootEventId: String,
    val highest: BoardAttentionKind,
    val firstSeq: Long,
    val latestSeq: Long,
    val entries: List<BoardAttentionEntry>,
)

fun projectBoardAttention(
    events: List<BoardEvent>,
    receipts: Map<String, BoardReceiptState>,
): List<BoardAttentionItem> {
    val answered = HashSet<String>()
    for (event in events) {
        if (event.kind == BoardEventKind.ANSWER) {
            val replyTo = event.replyTo
            if (replyTo != null) answered.add(replyTo)
        }
    }
    val grouped = LinkedHashMap<String, MutableList<BoardAttentionEntry>>()
    for (event in events) {
        if (receipts[event.eventId] == BoardReceiptState.RESOLVED) continue
        if (answered.contains(event.eventId)) continue
        val kind = boardAttentionKind(event) ?: continue
        val bucket = grouped.getOrPut(event.rootEventId) { ArrayList() }
        bucket.add(
            BoardAttentionEntry(
                eventId = event.eventId,
                seq = event.seq,
                kind = kind,
                author = event.author,
                text = event.text,
            ),
        )
    }
    val items = ArrayList<BoardAttentionItem>(grouped.size)
    for ((root, bucket) in grouped) {
        val ordered = bucket.sortedBy { it.seq }
        items.add(
            BoardAttentionItem(
                rootEventId = root,
                highest = ordered.minOf { it.kind },
                firstSeq = ordered.first().seq,
                latestSeq = ordered.last().seq,
                entries = ordered,
            ),
        )
    }
    items.sortWith(compareBy({ it.highest }, { it.firstSeq }, { it.rootEventId }))
    return items
}

/** One member row (board-core.ts:91-106); the optional fields feed the overview's Members list. */
data class BoardMembership(
    val memberId: String,
    val active: Boolean,
    val threadKey: String = memberId,
    val origin: BoardMemberOrigin = BoardMemberOrigin.EXPLICIT_JOIN,
    val alias: String? = null,
    val hostName: String? = null,
    val channels: List<String> = emptyList(),
    val status: BoardMemberStatus? = null,
    val muted: Boolean = false,
    val lastReadSeq: Long = 0,
)

enum class BoardMemberOrigin { OWNER, IMPLICIT_CHILD, EXPLICIT_JOIN }

/** board-core.ts:77. */
enum class BoardMemberStatus { WORKING, WAITING, DONE, MUTED }

/** board-core.ts:78; the overview also shows Muted for members (MobileBoardOverview.tsx:23-26). */
enum class BoardOutcomeStatus { NEEDS_YOU, WORKING, DONE, WAITING }

data class BoardGoal(val title: String, val line: String)

/** board-core.ts:144-153. */
data class BoardOutcome(
    val id: String,
    val text: String,
    val index: Int = 0,
    val status: BoardOutcomeStatus? = null,
    val latestSeq: Long? = null,
    val channel: String? = null,
    val members: List<String> = emptyList(),
    val hostNames: List<String> = emptyList(),
)

/** The plan half of a board patch: summary goal, plan revision, read-only flags and outcomes. */
data class BoardPlanView(
    val goal: BoardGoal? = null,
    val revision: Long = 0,
    val readOnly: Boolean = false,
    val tombstoned: Boolean = false,
    val outcomes: List<BoardOutcome> = emptyList(),
) {
    /** boardPresentation.ts:7-8. */
    val isReadOnly: Boolean get() = readOnly || tombstoned
}

data class BoardPlanOutcomeInput(
    val id: String,
    val text: String,
    val channel: String? = null,
    val members: List<String> = emptyList(),
)

/** useMobileBoard.ts:28 updatePlan input; the host answers a stale revision with `plan_conflict`. */
data class BoardPlanInput(
    val expectedRevision: Long,
    val goal: BoardGoal?,
    val outcomes: List<BoardPlanOutcomeInput>,
)

const val BOARD_PLAN_CONFLICT_CODE = "plan_conflict"
val BOARD_PLAN_CONFLICT_MESSAGE: Wave11FText = Wave11FText.Res(R.string.w11f_board_plan_conflict)
val BOARD_READ_ONLY_MESSAGE: Wave11FText = Wave11FText.Res(R.string.w11f_board_read_only_notice)

/** boardPresentation.ts:9-10: three outcomes until the person asks for all of them. */
fun visibleBoardOutcomes(outcomes: List<BoardOutcome>, expanded: Boolean): List<BoardOutcome> =
    if (expanded) outcomes else outcomes.take(3)

/** MobileBoardOverview.tsx:36-44: every current outcome keeps its id, text, channel and members; the new one is added last. */
fun boardPlanWithOutcome(plan: BoardPlanView, id: String, text: String): BoardPlanInput = BoardPlanInput(
    expectedRevision = plan.revision,
    goal = plan.goal,
    outcomes = plan.outcomes.map { BoardPlanOutcomeInput(it.id, it.text, it.channel?.takeIf(String::isNotEmpty), it.members) } +
        BoardPlanOutcomeInput(id, text.trim()),
)

fun boardOutcomeStatusLabel(status: BoardOutcomeStatus?): Wave11FText = when (status ?: BoardOutcomeStatus.WAITING) {
    BoardOutcomeStatus.NEEDS_YOU -> Wave11FText.Res(R.string.w11f_board_needs_you)
    BoardOutcomeStatus.WORKING -> Wave11FText.Res(R.string.w11f_board_status_working)
    BoardOutcomeStatus.DONE -> Wave11FText.Res(R.string.w11f_board_status_done)
    BoardOutcomeStatus.WAITING -> Wave11FText.Res(R.string.w11f_board_status_waiting)
}

/** boardPresentation.ts:91-92. */
fun boardMemberStatus(member: BoardMembership): BoardMemberStatus = when {
    member.status == BoardMemberStatus.DONE -> BoardMemberStatus.DONE
    member.muted -> BoardMemberStatus.MUTED
    else -> member.status ?: BoardMemberStatus.WAITING
}

fun boardMemberStatusLabel(status: BoardMemberStatus): Wave11FText = when (status) {
    BoardMemberStatus.WORKING -> Wave11FText.Res(R.string.w11f_board_status_working)
    BoardMemberStatus.WAITING -> Wave11FText.Res(R.string.w11f_board_status_waiting)
    BoardMemberStatus.DONE -> Wave11FText.Res(R.string.w11f_board_status_done)
    BoardMemberStatus.MUTED -> Wave11FText.Res(R.string.w11f_board_status_muted)
}

/** boardPresentation.ts:89-90, with the thread key as the overview's fallback (MobileBoardOverview.tsx:135). */
fun boardMemberAlias(member: BoardMembership): String? = when {
    member.origin == BoardMemberOrigin.OWNER -> "@owner"
    !member.alias.isNullOrEmpty() -> "@" + member.alias.removePrefix("@")
    else -> null
}

enum class BoardPresence {
    ACTIVE,
    DEPARTED,
    UNKNOWN,
}

fun boardPresence(author: BoardAuthor, memberships: List<BoardMembership>): BoardPresence {
    if (author !is BoardAuthor.Member) return BoardPresence.UNKNOWN
    val rows = memberships.filter { it.memberId == author.memberId }
    if (rows.isEmpty()) return BoardPresence.UNKNOWN
    if (rows.any { it.active }) return BoardPresence.ACTIVE
    return BoardPresence.DEPARTED
}

private fun latestDoneSeq(memberId: String, events: List<BoardEvent>): Long {
    var latest = 0L
    for (event in events) {
        val author = event.author
        if (event.kind == BoardEventKind.DONE && author is BoardAuthor.Member && author.memberId == memberId && event.seq > latest) {
            latest = event.seq
        }
    }
    return latest
}

fun isBoardAttentionEntryStale(
    entry: BoardAttentionEntry,
    events: List<BoardEvent>,
    memberships: List<BoardMembership>,
): Boolean {
    val author = entry.author
    if (entry.kind == BoardAttentionKind.EMERGENCY || author !is BoardAuthor.Member) return false
    val finishedLater = latestDoneSeq(author.memberId, events) > entry.seq
    return finishedLater || boardPresence(author, memberships) == BoardPresence.DEPARTED
}

fun isBoardAttentionItemStale(
    item: BoardAttentionItem,
    events: List<BoardEvent>,
    memberships: List<BoardMembership>,
): Boolean {
    if (item.entries.isEmpty()) return false
    return item.entries.all { isBoardAttentionEntryStale(it, events, memberships) }
}

fun boardNeedsYouCount(
    items: List<BoardAttentionItem>,
    events: List<BoardEvent>,
    memberships: List<BoardMembership>,
): Int {
    if (items.isEmpty()) return 0
    val latestDoneSeqByMember = HashMap<String, Long>()
    for (event in events) {
        val author = event.author
        if (event.kind == BoardEventKind.DONE && author is BoardAuthor.Member) {
            val prev = latestDoneSeqByMember[author.memberId] ?: 0L
            if (event.seq > prev) latestDoneSeqByMember[author.memberId] = event.seq
        }
    }
    val presenceByMember = HashMap<String, BoardPresence>(memberships.size * 2)
    for (member in memberships) {
        val prev = presenceByMember[member.memberId]
        presenceByMember[member.memberId] = if (member.active || prev == BoardPresence.ACTIVE) {
            BoardPresence.ACTIVE
        } else {
            BoardPresence.DEPARTED
        }
    }
    var count = 0
    for (item in items) {
        val stale = item.entries.isNotEmpty() && item.entries.all { entry ->
            val author = entry.author
            if (entry.kind == BoardAttentionKind.EMERGENCY || author !is BoardAuthor.Member) {
                false
            } else {
                (latestDoneSeqByMember[author.memberId] ?: 0L) > entry.seq ||
                    presenceByMember[author.memberId] == BoardPresence.DEPARTED
            }
        }
        if (!stale) count += 1
    }
    return count
}

fun boardStaleBadge(
    item: BoardAttentionItem,
    events: List<BoardEvent>,
    memberships: List<BoardMembership>,
): Wave11FText? {
    if (!isBoardAttentionItemStale(item, events, memberships)) return null
    val newest = item.entries.last()
    return if (boardPresence(newest.author, memberships) == BoardPresence.DEPARTED) {
        Wave11FText.Res(R.string.w11f_board_left_the_board)
    } else {
        Wave11FText.Res(R.string.w11f_board_finished)
    }
}

fun boardStaleHeader(count: Int): Wave11FText =
    Wave11FText.Res(R.string.w11f_board_left_or_finished_count, count)

data class BoardChannel(
    val name: String,
    val createdAtMs: Long,
)

const val BOARD_CHANNEL_ALL = "all"
const val BOARD_CHANNEL_MAIN = "main"

fun boardChannels(channels: List<BoardChannel>): List<String> {
    val others = channels.filter { it.name != BOARD_CHANNEL_MAIN }.sortedBy { it.createdAtMs }
    if (others.isEmpty()) return emptyList()
    return listOf(BOARD_CHANNEL_ALL, BOARD_CHANNEL_MAIN) + others.map { it.name }.distinct()
}

fun boardEventsForChannel(events: List<BoardEvent>, channel: String): List<BoardEvent> {
    val selected = if (channel == BOARD_CHANNEL_ALL) {
        events
    } else {
        events.filter { (it.channel?.takeIf(String::isNotEmpty) ?: BOARD_CHANNEL_MAIN) == channel }
    }
    return selected.sortedBy { it.seq }
}

/** RN MobileBoardTimeline.tsx:45 temporary highlight duration in milliseconds. */
const val BOARD_JUMP_HIGHLIGHT_MS = 200L

/**
 * Pure resolution of a tap on `#seq` (RN boardPresentation.ts:93-94 `mobileChannelForJump`,
 * MobileBoardTimeline.tsx:48,51): target channel, index within the sorted channel timeline, and
 * LazyColumn item index in [ThreadBoardBody].
 */
data class BoardEventJumpResolution(
    val seq: Long,
    val channel: String,
    val timelineIndex: Int?,
    val listItemIndex: Int?,
) {
    val isMissing: Boolean get() = timelineIndex == null
}

/** RN boardPresentation.ts:93-94 `mobileChannelForJump`: keep selected channel only if `#seq` belongs to it. */
fun boardChannelForJump(events: List<BoardEvent>, selectedChannel: String, seq: Long): String {
    val eventChannel = events.firstOrNull { it.seq == seq }?.channel?.takeIf(String::isNotEmpty) ?: BOARD_CHANNEL_MAIN
    return if (eventChannel == selectedChannel) selectedChannel else BOARD_CHANNEL_ALL
}

/** LazyColumn item index of the Activity header card in [ThreadBoardBody] (narrow stacks overview + needs-you above). */
fun boardActivityHeaderItemIndex(wide: Boolean, hasChannels: Boolean): Int =
    (if (wide) 0 else 2) + (if (hasChannels) 1 else 0)

/** Maps `#seq` to the target channel, sorted timeline index, and activity LazyColumn index. */
fun resolveBoardEventJump(
    events: List<BoardEvent>,
    selectedChannel: String,
    seq: Long,
    wide: Boolean,
    hasChannels: Boolean,
): BoardEventJumpResolution {
    val targetChannel = boardChannelForJump(events, selectedChannel, seq)
    val timeline = boardEventsForChannel(events, targetChannel)
    val timelineIndex = timeline.indexOfFirst { it.seq == seq }.takeIf { it >= 0 }
    val firstTimelineIndex = boardActivityHeaderItemIndex(wide = wide, hasChannels = hasChannels) + 1
    return BoardEventJumpResolution(
        seq = seq,
        channel = targetChannel,
        timelineIndex = timelineIndex,
        listItemIndex = timelineIndex?.let { firstTimelineIndex + it },
    )
}

enum class BoardPostKind {
    INSTRUCTION,
    ANSWER,
}

data class BoardPostInput(
    val kind: BoardPostKind,
    val text: String,
    val to: List<String> = emptyList(),
    val replyTo: String? = null,
    val urgent: Boolean = false,
    val channel: String? = null,
    val outcomeId: String? = null,
)

sealed interface BoardWriteResult {
    data object Ok : BoardWriteResult
    data class Refused(val code: String, val message: String? = null) : BoardWriteResult
}

private data class BoardPostPayload(
    val kind: BoardPostKind,
    val text: String,
    val replyTo: String?,
    val urgent: Boolean,
    val channel: String?,
    val outcomeId: String?,
)

private data class BoardPostAttempt(
    val payload: BoardPostPayload,
    val id: String,
)

class BoardPostAttempts(private val newId: () -> String) {
    private val latest = HashMap<List<String>, BoardPostAttempt>()

    fun idFor(input: BoardPostInput): String {
        val recipients = input.to.toList()
        val payload = BoardPostPayload(input.kind, input.text, input.replyTo, input.urgent, input.channel, input.outcomeId)
        val previous = latest[recipients]
        if (previous != null && previous.payload == payload) return previous.id
        val id = newId()
        latest[recipients] = BoardPostAttempt(payload, id)
        return id
    }

    fun onAcked(input: BoardPostInput, clientRequestId: String) {
        val recipients = input.to.toList()
        val current = latest[recipients]
        if (current != null && current.id == clientRequestId) latest.remove(recipients)
    }
}

fun boardResolveErrorMessage(code: String): Wave11FText {
    return if (code == "forbidden") {
        Wave11FText.Res(R.string.w11f_board_resolve_forbidden)
    } else {
        Wave11FText.Res(R.string.w11f_board_resolve_failed)
    }
}

fun boardMenuSubtitle(needsYou: Int, active: Int): List<Wave11FText> {
    val parts = ArrayList<Wave11FText>(2)
    if (needsYou > 0) parts.add(Wave11FText.Res(R.string.w11f_board_need_you_count, needsYou))
    if (active > 0) parts.add(Wave11FText.Res(R.string.w11f_board_active_count, active))
    return parts
}

private val BOARD_WAKE_ID = Regex("""^\[board wake\] (?:Board (\S+) has event |Your board\.wait on board (\S+) has )""")

fun parseBoardWakeId(text: String): String? {
    val match = BOARD_WAKE_ID.find(text) ?: return null
    val board = match.groupValues[1]
    if (board.isNotEmpty()) return board
    val waited = match.groupValues[2]
    return waited.ifEmpty { null }
}

interface ThreadBoardClient {
    suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState): BoardWriteResult
    suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult
    suspend fun updatePlan(boardId: String, input: BoardPlanInput): BoardWriteResult
    /** The plan as the host holds it now, to edit it or to merge a conflict; null when it cannot be read. */
    suspend fun readPlan(boardId: String): BoardPlanView? = null

    /** Re-attaches the board so a fresh snapshot replaces a stale plan (useMobileBoard.ts:283 retry). */
    fun reload(boardId: String)
}

// region Quick steer (apps/mobile/src/features/board/boardSteerDraft.ts, MobileBoardSteer.tsx)

/** One send: the exact draft that was sent, its trimmed text and a request id kept for retries. */
data class BoardSteerAttempt(val memberId: String, val draft: String, val text: String, val clientRequestId: String)

/**
 * Quick steer state for one board (boardSteerDraft.ts:15-35 plus MobileBoardSteer.tsx:21-22). Drafts belong to the
 * member they were typed for; a failed send is kept per member so a retry reuses its id.
 */
data class BoardSteerState(
    val target: String? = null,
    val drafts: Map<String, String> = emptyMap(),
    val held: Boolean = false,
    val urgent: Boolean = false,
    val pending: BoardSteerAttempt? = null,
    val failed: Map<String, BoardSteerAttempt> = emptyMap(),
    val editedWhileSending: Boolean = false,
)

sealed interface BoardSteerRecipient {
    data class Member(val memberId: String) : BoardSteerRecipient
    data class Departed(val memberId: String) : BoardSteerRecipient
    data object None : BoardSteerRecipient
}

/** boardSteerDraft.ts:41-52: the picked member while active, never a silent substitute once they left. */
fun steerRecipient(state: BoardSteerState, activeMemberIds: List<String>): BoardSteerRecipient {
    val target = state.target
    if (target != null) {
        return if (target in activeMemberIds) BoardSteerRecipient.Member(target) else BoardSteerRecipient.Departed(target)
    }
    val first = activeMemberIds.firstOrNull() ?: return BoardSteerRecipient.None
    return BoardSteerRecipient.Member(first)
}

fun steerRecipientId(recipient: BoardSteerRecipient): String? = when (recipient) {
    is BoardSteerRecipient.Member -> recipient.memberId
    is BoardSteerRecipient.Departed -> recipient.memberId
    BoardSteerRecipient.None -> null
}

fun steerDraft(state: BoardSteerState, recipient: BoardSteerRecipient): String =
    steerRecipientId(recipient)?.let { state.drafts[it] } ?: ""

/** Typing binds the draft to its member and drops that member's failed attempt (MobileBoardSteer.tsx:24-33). */
fun editSteerDraft(state: BoardSteerState, memberId: String, draft: String): BoardSteerState {
    if (state.drafts[memberId] == draft) return state
    return state.copy(
        target = memberId,
        drafts = state.drafts + (memberId to draft),
        failed = state.failed - memberId,
        editedWhileSending = state.editedWhileSending || state.pending?.memberId == memberId,
    )
}

/**
 * Picking a member (MobileBoardSteer.tsx:114-121 and boardSteerDraft.ts:69-84): a draft left for a departed member
 * moves only to a member without a draft of their own, and never when it was already sent or failed.
 */
fun pickSteerTarget(state: BoardSteerState, memberId: String, activeMemberIds: List<String>): BoardSteerState {
    val previous = state.target
    if (previous != null && (state.pending?.memberId == previous || state.failed.containsKey(previous))) {
        return state.copy(target = memberId)
    }
    val orphan = if (previous != null && previous != memberId && previous !in activeMemberIds) {
        state.drafts[previous] ?: ""
    } else {
        ""
    }
    if (orphan.isBlank() || (state.drafts[memberId] ?: "").isNotBlank()) return state.copy(target = memberId)
    return state.copy(target = memberId, drafts = state.drafts - previous!! + (memberId to orphan))
}

/** boardSteerDraft.ts:86-99: reuse the failed attempt's id when the same text goes to the same member. */
fun nextSteerAttempt(state: BoardSteerState, memberId: String, draft: String, newRequestId: () -> String): BoardSteerAttempt? {
    val text = draft.trim()
    if (state.pending != null || text.isEmpty()) return null
    val failed = state.failed[memberId]
    val id = if (failed != null && failed.text == text) failed.clientRequestId else newRequestId()
    return BoardSteerAttempt(memberId, draft, text, id)
}

/** boardSteerDraft.ts:105-122 plus the edited-while-sending rule of MobileBoardSteer.tsx:84-88. */
fun finishSteerSend(state: BoardSteerState, attempt: BoardSteerAttempt, ok: Boolean): BoardSteerState {
    if (state.editedWhileSending) return state.copy(pending = null, editedWhileSending = false)
    val pending = if (state.pending?.clientRequestId == attempt.clientRequestId) null else state.pending
    if (!ok) return state.copy(pending = pending, failed = state.failed + (attempt.memberId to attempt))
    val failed = state.failed - attempt.memberId
    if (state.drafts[attempt.memberId] != attempt.draft) return state.copy(pending = pending, failed = failed)
    return state.copy(pending = pending, failed = failed, drafts = state.drafts - attempt.memberId)
}

/** boardPresentation.ts:18: the member's thread title, else the first 12 characters of the id. */
fun boardMemberDisplay(memberId: String, title: String?): String =
    title?.takeIf { it.isNotEmpty() } ?: memberId.take(12)

fun boardSteerDepartedNotice(name: String): Wave11FText =
    Wave11FText.Res(R.string.w11f_board_steer_departed, name)

val BOARD_STEER_HELD_NOTICE: Wave11FText = Wave11FText.Res(R.string.w11f_board_steer_held)

// endregion

