package si.goat.mobile.features.threads.list

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.features.threads.ThreadListStatus

/**
 * Pure OPT-19 (`PR #6404`) visibility gate: returns ONLY the entry keys that are currently
 * visible in the viewport AND actively ticking (running/waiting rows with a live run start
 * timestamp, or visible running bot-fold rows). Offscreen running rows NEVER tick.
 */
fun resolveVisibleActiveTickKeys(
    visibleItemKeys: Set<String>,
    entries: List<ThreadListV2Entry>,
): Set<String> {
    if (visibleItemKeys.isEmpty() || entries.isEmpty()) return emptySet()
    val ticking = HashSet<String>()
    for (entry in entries) {
        if (entry.key !in visibleItemKeys) continue
        when (entry) {
            is ThreadListV2Entry.ThreadRow -> {
                val activeStatus = entry.status == ThreadListStatus.WORKING || entry.status == ThreadListStatus.WAITING
                if (activeStatus && entry.thread.activeRunStartedAtMs != null) {
                    ticking.add(entry.key)
                }
            }
            is ThreadListV2Entry.BotsFoldRow -> {
                if (entry.thread.isRunning && entry.thread.activeRunStartedAtMs != null) {
                    ticking.add(entry.key)
                }
            }
            else -> Unit
        }
    }
    return ticking
}

/** Clock runs strictly when at least one visible row is actively ticking and the list is not flinging. */
fun shouldRunVisibleTickClock(
    visibleActiveTickKeys: Set<String>,
    isScrollInProgress: Boolean,
): Boolean = visibleActiveTickKeys.isNotEmpty() && !isScrollInProgress

/** Compact tabular elapsed-time formatter for visible active thread rows (`PR #6404`). */
fun formatVisibleElapsedDuration(startedAtMs: Long, nowMs: Long): String {
    val totalSeconds = ((nowMs - startedAtMs) / 1_000L).coerceAtLeast(0L)
    val hours = totalSeconds / 3_600L
    val minutes = (totalSeconds % 3_600L) / 60L
    val seconds = totalSeconds % 60L
    return when {
        hours > 0L -> if (minutes > 0L) "${hours}h ${minutes}m" else "${hours}h"
        minutes > 0L -> if (seconds > 0L) "${minutes}m ${seconds}s" else "${minutes}m"
        else -> "${seconds}s"
    }
}

/**
 * Hosts one lifecycle-aware 1 Hz tick clock gated strictly on visible active rows (`PR #6404`,
 * OPT-19). Emits `0` ticks when all running rows are offscreen or collapsed, and pauses during scroll.
 */
@Composable
internal fun rememberVisibleActiveTickState(
    listState: LazyListState,
    entries: List<ThreadListV2Entry>,
    clockEpochMs: () -> Long,
): Pair<Set<String>, Long> {
    val latestEntries by rememberUpdatedState(entries)
    val latestClock by rememberUpdatedState(clockEpochMs)
    val visibleActiveKeys by remember(listState) {
        derivedStateOf {
            val visibleKeys = listState.layoutInfo.visibleItemsInfo
                .mapNotNullTo(HashSet()) { it.key as? String }
            resolveVisibleActiveTickKeys(visibleKeys, latestEntries)
        }
    }
    val shouldTick by remember(listState) {
        derivedStateOf {
            shouldRunVisibleTickClock(visibleActiveKeys, listState.isScrollInProgress)
        }
    }
    var tickNowMs by remember { mutableLongStateOf(latestClock()) }
    val lifecycleOwner = LocalLifecycleOwner.current
    LaunchedEffect(shouldTick, lifecycleOwner) {
        if (!shouldTick) return@LaunchedEffect
        lifecycleOwner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                tickNowMs = latestClock()
                delay(1_000L)
            }
        }
    }
    return visibleActiveKeys to tickNowMs
}
