package si.goat.mobile.features.threads.board

import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText

const val BOARD_DEFAULT_VISIBLE_MEMBERS = 8
const val BOARD_MEMBER_PAGE_SIZE = 16
const val BOARD_DEFAULT_VISIBLE_RECIPIENTS = 24
const val BOARD_RECIPIENT_PAGE_SIZE = 24
const val BOARD_DEFAULT_VISIBLE_ACTIVITY = 50
const val BOARD_ACTIVITY_PAGE_SIZE = 50

/**
 * Cached O(1)-indexed derived projections for [ThreadBoardUiState], matching iOS Build 19
 * `ThreadBoardViewModel+Projections.swift` (`seq 844`): eliminates per-recomposition O(N^2)
 * scans/sorts on 300-member / 1,000-post coordinator boards while preserving exact semantics.
 */
data class ThreadBoardProjectionCache(
    val sortedEvents: List<BoardEvent>,
    val eventIndexById: Map<String, Int>,
    val eventBySeq: Map<Long, BoardEvent>,
    val activeMembers: List<BoardMembership>,
    val activeMemberIds: List<String>,
    val activeMemberIdSet: Set<String>,
    val memberById: Map<String, BoardMembership>,
    val memberDisplayNameById: Map<String, String>,
    val visibleMembers: List<BoardMembership>,
    val hasMoreMembers: Boolean,
    val remainingMembersCount: Int,
    val canCollapseMembers: Boolean,
    val visibleRecipientIds: List<String>,
    val hasMoreRecipients: Boolean,
    val remainingRecipientsCount: Int,
    val attention: List<BoardAttentionItem>,
    val liveAttention: List<BoardAttentionItem>,
    val staleAttention: List<BoardAttentionItem>,
    val staleBadgeByRootId: Map<String, Wave11FText>,
    val needsYou: Int,
    val channels: List<String>,
    val timeline: List<BoardEvent>,
    val visibleTimeline: List<BoardEvent>,
    val earlierActivityCount: Int,
    val hasEarlierActivity: Boolean,
    val rescueRows: List<BoardRescueMemberRow>,
    val rescueRowByMemberId: Map<String, BoardRescueMemberRow>,
)

/** O(N) latest-wins deduplication for board events, preserving ascending `seq` order with a zero-alloc fast path. */
internal fun deduplicateAndSortBoardEvents(events: List<BoardEvent>): List<BoardEvent> {
    if (events.size <= 1) return events
    var alreadyOrderedAndUnique = true
    val seen = HashSet<String>(events.size * 2)
    var prevSeq = Long.MIN_VALUE
    for (event in events) {
        if (!seen.add(event.eventId) || event.seq < prevSeq) {
            alreadyOrderedAndUnique = false
            break
        }
        prevSeq = event.seq
    }
    if (alreadyOrderedAndUnique) return events
    val latestById = LinkedHashMap<String, BoardEvent>(events.size)
    for (event in events) {
        latestById[event.eventId] = event
    }
    return latestById.values.sortedBy { it.seq }
}

/** O(N) latest-wins deduplication for memberships by `memberId`. */
internal fun deduplicateBoardMemberships(memberships: List<BoardMembership>): List<BoardMembership> {
    if (memberships.size <= 1) return memberships
    var allUnique = true
    val seen = HashSet<String>(memberships.size * 2)
    for (member in memberships) {
        if (!seen.add(member.memberId)) {
            allUnique = false
            break
        }
    }
    if (allUnique) return memberships
    val latestById = LinkedHashMap<String, BoardMembership>(memberships.size)
    for (member in memberships) {
        latestById[member.memberId] = member
    }
    return latestById.values.toList()
}

/** O(N) latest-wins deduplication for plan outcomes by `id`. */
internal fun deduplicateBoardOutcomes(outcomes: List<BoardOutcome>): List<BoardOutcome> {
    if (outcomes.size <= 1) return outcomes
    var allUnique = true
    val seen = HashSet<String>(outcomes.size * 2)
    for (outcome in outcomes) {
        if (!seen.add(outcome.id)) {
            allUnique = false
            break
        }
    }
    if (allUnique) return outcomes
    val latestById = LinkedHashMap<String, BoardOutcome>(outcomes.size)
    for (outcome in outcomes) {
        latestById[outcome.id] = outcome
    }
    return latestById.values.toList()
}

/** O(N) deduplication of board channels, filtering empty/`all` names and deduplicating by name. */
internal fun deduplicateBoardChannels(channels: List<BoardChannel>): List<BoardChannel> {
    if (channels.isEmpty()) return emptyList()
    val byName = LinkedHashMap<String, BoardChannel>(channels.size)
    for (ch in channels) {
        val clean = ch.name.trim()
        if (clean.isEmpty() || clean == BOARD_CHANNEL_ALL) continue
        val prev = byName[clean]
        if (prev == null || ch.createdAtMs < prev.createdAtMs) {
            byName[clean] = if (clean == ch.name) ch else ch.copy(name = clean)
        }
    }
    return byName.values.toList()
}

internal fun buildBoardProjectionCache(state: ThreadBoardUiState): ThreadBoardProjectionCache {
    val sortedEvents = deduplicateAndSortBoardEvents(state.events)
    val eventIndexById = HashMap<String, Int>(sortedEvents.size * 2)
    val eventBySeq = HashMap<Long, BoardEvent>(sortedEvents.size * 2)
    val latestDoneSeqByMember = HashMap<String, Long>()
    for ((idx, event) in sortedEvents.withIndex()) {
        eventIndexById[event.eventId] = idx
        eventBySeq[event.seq] = event
        val author = event.author
        if (event.kind == BoardEventKind.DONE && author is BoardAuthor.Member) {
            val prev = latestDoneSeqByMember[author.memberId] ?: 0L
            if (event.seq > prev) latestDoneSeqByMember[author.memberId] = event.seq
        }
    }

    val presenceByMember = HashMap<String, BoardPresence>(state.memberships.size * 2)
    val memberById = LinkedHashMap<String, BoardMembership>(state.memberships.size * 2)
    for (m in state.memberships) {
        memberById[m.memberId] = m
        val prev = presenceByMember[m.memberId]
        presenceByMember[m.memberId] = when {
            m.active || prev == BoardPresence.ACTIVE -> BoardPresence.ACTIVE
            else -> BoardPresence.DEPARTED
        }
    }

    val attention = projectBoardAttention(sortedEvents, state.receipts)
    val liveAttention = ArrayList<BoardAttentionItem>(attention.size)
    val staleAttention = ArrayList<BoardAttentionItem>()
    val staleBadgeByRootId = HashMap<String, Wave11FText>()
    val liveAttentionMemberIds = HashSet<String>()

    fun isEntryStaleFast(entry: BoardAttentionEntry): Boolean {
        val author = entry.author
        if (entry.kind == BoardAttentionKind.EMERGENCY || author !is BoardAuthor.Member) return false
        val doneSeq = latestDoneSeqByMember[author.memberId] ?: 0L
        return doneSeq > entry.seq || presenceByMember[author.memberId] == BoardPresence.DEPARTED
    }

    for (item in attention) {
        val stale = item.entries.isNotEmpty() && item.entries.all(::isEntryStaleFast)
        if (stale) {
            staleAttention.add(item)
            val newestAuthor = item.entries.last().author
            val isDeparted = newestAuthor is BoardAuthor.Member &&
                presenceByMember[newestAuthor.memberId] == BoardPresence.DEPARTED
            staleBadgeByRootId[item.rootEventId] = if (isDeparted) {
                Wave11FText.Res(R.string.w11f_board_left_the_board)
            } else {
                Wave11FText.Res(R.string.w11f_board_finished)
            }
        } else {
            liveAttention.add(item)
            for (entry in item.entries) {
                val author = entry.author
                if (author is BoardAuthor.Member) liveAttentionMemberIds.add(author.memberId)
            }
        }
    }

    // Prioritize active members: live-attention -> WORKING -> remaining active (preserving relative order).
    val needsYouMembers = ArrayList<BoardMembership>()
    val workingMembers = ArrayList<BoardMembership>()
    val otherActiveMembers = ArrayList<BoardMembership>()
    val seenActive = HashSet<String>(state.memberships.size * 2)
    for (m in state.memberships) {
        if (!m.active || !seenActive.add(m.memberId)) continue
        when {
            m.memberId in liveAttentionMemberIds -> needsYouMembers.add(m)
            boardMemberStatus(m) == BoardMemberStatus.WORKING -> workingMembers.add(m)
            else -> otherActiveMembers.add(m)
        }
    }
    val activeMembers = ArrayList<BoardMembership>(
        needsYouMembers.size + workingMembers.size + otherActiveMembers.size,
    ).apply {
        addAll(needsYouMembers)
        addAll(workingMembers)
        addAll(otherActiveMembers)
    }
    val activeMemberIds = activeMembers.map { it.memberId }
    val activeMemberIdSet = activeMemberIds.toHashSet()
    val memberDisplayNameById = HashMap<String, String>(memberById.size * 2)
    for ((memberId, membership) in memberById) {
        memberDisplayNameById[memberId] = boardMemberDisplay(memberId, state.threadTitles[membership.threadKey])
    }

    val safeMemberLimit = state.memberVisibleLimit.coerceAtLeast(BOARD_DEFAULT_VISIBLE_MEMBERS)
    val visibleMembers = if (activeMembers.size <= safeMemberLimit) {
        activeMembers
    } else {
        activeMembers.subList(0, safeMemberLimit)
    }
    val remainingMembersCount = (activeMembers.size - visibleMembers.size).coerceAtLeast(0)
    val canCollapseMembers = activeMembers.size > BOARD_DEFAULT_VISIBLE_MEMBERS &&
        visibleMembers.size > BOARD_DEFAULT_VISIBLE_MEMBERS

    val safeRecipientLimit = state.recipientVisibleLimit.coerceAtLeast(BOARD_DEFAULT_VISIBLE_RECIPIENTS)
    val visibleRecipientIds = if (activeMemberIds.size <= safeRecipientLimit) {
        activeMemberIds
    } else {
        val base = ArrayList<String>(safeRecipientLimit + 1)
        for (i in 0 until safeRecipientLimit) base.add(activeMemberIds[i])
        val picked = state.steer.target
        if (picked != null && picked in activeMemberIdSet && picked !in base) {
            base.add(picked)
        }
        base
    }
    val remainingRecipientsCount = (activeMemberIds.size - visibleRecipientIds.size).coerceAtLeast(0)

    val channels = boardChannels(state.channelRecords)
    val timeline = if (state.channel == BOARD_CHANNEL_ALL) {
        sortedEvents
    } else {
        sortedEvents.filter { (it.channel?.takeIf(String::isNotEmpty) ?: BOARD_CHANNEL_MAIN) == state.channel }
    }
    val safeActivityLimit = state.activityVisibleLimit.coerceAtLeast(BOARD_DEFAULT_VISIBLE_ACTIVITY)
    val visibleTimeline = if (timeline.size <= safeActivityLimit) {
        timeline
    } else {
        timeline.subList(timeline.size - safeActivityLimit, timeline.size)
    }
    val earlierActivityCount = (timeline.size - visibleTimeline.size).coerceAtLeast(0)

    val rescueRows = projectBoardRescueRows(
        memberships = activeMembers,
        remoteNodeId = state.remoteNodeId,
        threadTitles = state.threadTitles,
        activeRunIds = state.activeRunIds,
        forceStopAllowed = state.forceStopAllowed,
        threadForceStopSupported = state.threadForceStopSupported,
        inFlightActions = state.rescue.inFlightActions,
    )
    val rescueRowByMemberId = HashMap<String, BoardRescueMemberRow>(rescueRows.size * 2)
    for (row in rescueRows) rescueRowByMemberId[row.memberId] = row

    return ThreadBoardProjectionCache(
        sortedEvents = sortedEvents,
        eventIndexById = eventIndexById,
        eventBySeq = eventBySeq,
        activeMembers = activeMembers,
        activeMemberIds = activeMemberIds,
        activeMemberIdSet = activeMemberIdSet,
        memberById = memberById,
        memberDisplayNameById = memberDisplayNameById,
        visibleMembers = visibleMembers,
        hasMoreMembers = remainingMembersCount > 0,
        remainingMembersCount = remainingMembersCount,
        canCollapseMembers = canCollapseMembers,
        visibleRecipientIds = visibleRecipientIds,
        hasMoreRecipients = remainingRecipientsCount > 0,
        remainingRecipientsCount = remainingRecipientsCount,
        attention = attention,
        liveAttention = liveAttention,
        staleAttention = staleAttention,
        staleBadgeByRootId = staleBadgeByRootId,
        needsYou = liveAttention.size,
        channels = channels,
        timeline = timeline,
        visibleTimeline = visibleTimeline,
        earlierActivityCount = earlierActivityCount,
        hasEarlierActivity = earlierActivityCount > 0,
        rescueRows = rescueRows,
        rescueRowByMemberId = rescueRowByMemberId,
    )
}

/**
 * Counts how many direct LazyColumn items precede the Activity header in [ThreadBoardBody],
 * matching the virtualized card-slice layout in `ThreadBoardScreen` / `ThreadBoardOverview`.
 */
internal fun countBoardOverviewAndNeedsYouItems(
    state: ThreadBoardUiState,
    staleOpen: Boolean,
): Int {
    // Overview card slices:
    // - overview-goal (1)
    // - overview-outcomes-head (1) + visibleOutcomes.size + overview-outcomes-tail (1)
    // - optional members: overview-members-head (1) + visibleMembers.size + optional overview-members-controls (1)
    // - optional overview-plan-retry (1)
    // - overview-foot (1)
    var count = 1 + 1 + state.visibleOutcomes.size + 1 + 1
    if (state.visibleMembers.isNotEmpty()) {
        count += 1 + state.visibleMembers.size
        if (state.hasMoreMembers || state.canCollapseMembers) count += 1
    }
    if (state.showsPlanTryAgain) count += 1

    // Needs-you card slices:
    // - needs-you-head (1)
    // - liveAttention rows or empty notice (max(1, liveAttention.size))
    // - optional stale header (1) + optional stale rows if staleOpen
    // - needs-you-foot (1)
    count += 1 + maxOf(1, state.liveAttention.size) + 1
    if (state.staleAttention.isNotEmpty()) {
        count += 1
        if (staleOpen) count += state.staleAttention.size
    }
    return count
}

/** Resolves the exact LazyColumn scroll item index for `seq` in the virtualized card-slice activity list. */
internal fun resolveBoardLazyListJumpIndex(
    state: ThreadBoardUiState,
    seq: Long,
    wide: Boolean,
    staleOpen: Boolean,
): Int {
    val prefix = (if (wide) 0 else countBoardOverviewAndNeedsYouItems(state, staleOpen)) +
        (if (state.channels.isNotEmpty()) 1 else 0)
    // prefix is `activity-head`; optional `activity-load-earlier` sits at prefix + 1.
    val visibleIdx = state.visibleTimeline.indexOfFirst { it.seq == seq }
    if (visibleIdx < 0) return prefix
    return prefix + 1 + (if (state.hasEarlierActivity) 1 else 0) + visibleIdx
}
