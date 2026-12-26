package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.isHistoryGapId
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Local persistent store of each bot conversation's last-visited timestamp, matching RN
 * `useGoatBotVisitSnapshot.ts` (`localReads` + monotonic visit cursor).
 */
object GoatBotVisitStore {
    private const val KEY_PREFIX = "goat2.bot.visit."
    private val memory = ConcurrentHashMap<String, Long>()
    @Volatile private var backingStore: FleetKeyValueStore? = null

    fun attachStore(store: FleetKeyValueStore) {
        backingStore = store
    }

    fun conversationKey(environmentId: String, threadId: String): String {
        val env = environmentId.trim()
        val rawTid = HostScopedThreadId.parse(threadId.trim(), env).threadId
        return "$env:$rawTid"
    }

    fun lastVisitedAtMillis(environmentId: String?, threadId: String?): Long? {
        if (environmentId.isNullOrBlank() || threadId.isNullOrBlank()) return null
        val key = conversationKey(environmentId, threadId)
        memory[key]?.let { return it }
        val persisted = backingStore?.get("$KEY_PREFIX$key")?.toLongOrNull()
        if (persisted != null) {
            memory.putIfAbsent(key, persisted)
            return memory[key]
        }
        return null
    }

    /** Records a monotonic visit timestamp for [environmentId]/[threadId]. */
    fun recordVisit(environmentId: String?, threadId: String?, visitedAtMillis: Long): Long? {
        if (environmentId.isNullOrBlank() || threadId.isNullOrBlank() || visitedAtMillis <= 0L) return null
        val key = conversationKey(environmentId, threadId)
        val merged = memory.merge(key, visitedAtMillis) { old, next -> maxOf(old, next) } ?: visitedAtMillis
        backingStore?.put("$KEY_PREFIX$key", merged.toString())
        return merged
    }

    fun resetForTests() {
        memory.clear()
        backingStore = null
    }
}

/** A period during a focused visit when the person could not see the chat (`useGoatBotVisitSnapshot.ts`). */
data class GoatBotAwayInterval(
    val afterMillis: Long?,
    val upToMillis: Long?,
)

/** Snapshot of read boundaries captured once per focused visit before persisting the new visit cursor. */
data class GoatBotVisitSnapshot(
    val key: String,
    val readUpToMillis: Long?,
    val newestAtOpenMillis: Long?,
    val away: List<GoatBotAwayInterval> = emptyList(),
)

/** Computed "New" unread divider anchor & count (`goatBotUnread.ts`). */
data class GoatBotUnreadMark(
    val firstId: String,
    val count: numberAlias,
    val ids: List<String>,
)

private typealias numberAlias = Int

/** Timestamp when a bot-authored entry spoke to the user (`goatBotUnread.ts:4-8`). */
internal fun goatBotEntrySpokeAtMillis(entry: GoatBotEntry): Long? = when (entry) {
    is GoatBotEntry.Bot -> entry.createdAtMillis.takeIf { it > 0L }
    is GoatBotEntry.WorkResult -> entry.results.lastOrNull()?.atMillis?.takeIf { it > 0L }
    is GoatBotEntry.Event -> entry.createdAtMillis.takeIf { it > 0L && entry.isNotice }
    // An artifact card belongs to its reply, which counts already.
    is GoatBotEntry.HtmlRender -> entry.createdAtMillis.takeIf { it > 0L }
    else -> null
}

/**
 * Pure port of RN `goatBotUnreadMark` (`apps/mobile/src/features/goat-bot/goatBotUnread.ts:20-57`):
 * identifies bot entries that arrived after [readUpToMillis] up to [newestAtOpenMillis] or during
 * any recorded [away] interval, keeping previously marked [keptIds] stable across updates.
 */
fun computeGoatBotUnreadMark(
    entries: List<GoatBotEntry>,
    readUpToMillis: Long?,
    newestAtOpenMillis: Long?,
    keptIds: Set<String> = emptySet(),
    away: List<GoatBotAwayInterval> = emptyList(),
): GoatBotUnreadMark? {
    val spans = buildList<Pair<Long, Long>> {
        if (readUpToMillis != null && newestAtOpenMillis != null) {
            add(readUpToMillis to newestAtOpenMillis)
        }
        for (interval in away) {
            val upTo = interval.upToMillis ?: continue
            add((interval.afterMillis ?: Long.MIN_VALUE) to upTo)
        }
    }
    if (spans.isEmpty() && keptIds.isEmpty()) return null
    val ids = ArrayList<String>()
    var firstRow: String? = null
    for (entry in entries.sortedBy { it.createdAtMillis }) {
        val spoken = when {
            // Each result in a row counts, and the mark stands above the row.
            entry is GoatBotEntry.WorkResult -> entry.results.map { it.id to it.atMillis }
            else -> listOf(entry.id to (goatBotEntrySpokeAtMillis(entry) ?: if (entry.id in keptIds) 0L else continue))
        }
        val unread = spoken.filter { (id, at) -> id in keptIds || spans.any { (after, upTo) -> at > after && at <= upTo } }
        if (unread.isEmpty()) continue
        if (firstRow == null) firstRow = entry.id
        unread.mapTo(ids) { it.first }
    }
    val firstId = firstRow ?: return null
    return GoatBotUnreadMark(firstId = firstId, count = ids.size, ids = ids)
}

/** Extracts bot-authored entry ids eligible for the new-below counter (`useGoatBotNewBelow.ts:4-6`). */
fun goatBotNewBelowIds(entries: List<GoatBotEntry>): List<String> = entries.flatMap { entry ->
    when (entry) {
        is GoatBotEntry.Bot, is GoatBotEntry.HtmlRender -> listOf(entry.id)
        is GoatBotEntry.WorkResult -> entry.results.map { it.id }
        is GoatBotEntry.Event -> if (entry.isNotice && !isHistoryGapId(entry.id)) listOf(entry.id) else emptyList()
        else -> emptyList()
    }
}

/**
 * State for bot replies that arrived below while the user read earlier messages
 * (`apps/mobile/src/features/goat-bot/useGoatBotNewBelow.ts:14-60`).
 */
data class GoatBotNewBelowState(
    val scope: String,
    val known: List<String>,
    val unread: List<String>,
    val atEnd: Boolean,
) {
    val pillCount: Int
        get() = if (atEnd) 0 else unread.size
}

sealed interface GoatBotNewBelowAction {
    data class Messages(val ids: List<String>) : GoatBotNewBelowAction
    data class Scroll(val atEnd: Boolean) : GoatBotNewBelowAction
    data object CaughtUp : GoatBotNewBelowAction
}

fun initialGoatBotNewBelow(scope: String, ids: List<String>): GoatBotNewBelowState =
    GoatBotNewBelowState(scope = scope, known = ids, unread = emptyList(), atEnd = true)

fun reduceGoatBotNewBelow(
    state: GoatBotNewBelowState,
    action: GoatBotNewBelowAction,
): GoatBotNewBelowState = when (action) {
    is GoatBotNewBelowAction.Messages -> {
        val knownSet = state.known.toHashSet()
        var lastKnown = -1
        action.ids.forEachIndexed { idx, id ->
            if (id in knownSet) lastKnown = idx
        }
        val added = action.ids.filter { it !in knownSet }
        if (added.isEmpty()) {
            state
        } else {
            val disjoint = lastKnown < 0 && state.known.isNotEmpty()
            val fresh = if (disjoint) {
                emptyList()
            } else {
                action.ids.drop(lastKnown + 1).filter { it !in knownSet }
            }
            val next = state.copy(known = state.known + added)
            if (state.atEnd || fresh.isEmpty()) next else next.copy(unread = state.unread + fresh)
        }
    }
    is GoatBotNewBelowAction.Scroll -> {
        if (action.atEnd == state.atEnd) {
            state
        } else if (action.atEnd) {
            state.copy(atEnd = true, unread = emptyList())
        } else {
            state.copy(atEnd = false)
        }
    }
    GoatBotNewBelowAction.CaughtUp -> {
        if (state.unread.isEmpty()) state else state.copy(unread = emptyList())
    }
}

internal fun newMessagesPillText(count: Int): String =
    "$count new message${if (count == 1) "" else "s"}"

/**
 * Horizontal `"New"` unread divider placed directly above the first unread bot entry
 * (`GoatBotUnreadMarker.tsx:121-150`).
 */
@Composable
internal fun GoatBotUnreadDividerRow(modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val copy = threadCopy()
    val heading = copy("New messages")
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 12.dp)
            .testTag("goat-bot-unread-divider")
            .semantics(mergeDescendants = true) { contentDescription = heading },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
        )
        Text(
            text = copy("New"),
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
        )
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
        )
    }
}

/**
 * Floating top pill when unread bot messages sit above the viewport (`GoatBotUnreadMarker.tsx:153-185`).
 */
@Composable
internal fun GoatBotUnreadAbovePill(
    count: Int,
    onJump: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val copy = threadCopy()
    val label = copy(newMessagesPillText(count))
    Surface(
        modifier = modifier.testTag("goat-bot-unread-above-pill"),
        shape = CircleShape,
        color = colors.screen,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 4.dp,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onJump)
                    .semantics(mergeDescendants = true) {
                        contentDescription = copy("$label, scrolls to the first")
                    }
                    .padding(start = 16.dp, end = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ArrowUpward,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                )
            }
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = copy("Hide new messages") },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}

/**
 * Floating bottom pill when new bot messages arrive while scrolled up (`GoatBotUnreadMarker.tsx:191-210`).
 */
@Composable
internal fun GoatBotNewBelowPill(
    count: Int,
    onJumpToNewest: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val copy = threadCopy()
    val label = copy(newMessagesPillText(count))
    Surface(
        modifier = modifier.testTag("goat-bot-new-below-pill"),
        shape = CircleShape,
        color = colors.screen,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 4.dp,
    ) {
        Row(
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onJumpToNewest)
                .semantics(mergeDescendants = true) {
                    contentDescription = copy("$label, scrolls to the newest")
                }
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.ArrowDownward,
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foreground,
            )
        }
    }
}
