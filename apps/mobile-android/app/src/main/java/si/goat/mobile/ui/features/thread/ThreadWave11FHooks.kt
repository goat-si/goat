package si.goat.mobile.ui.features.thread

import si.goat.mobile.features.conversationfind.HistorySearchClient
import si.goat.mobile.features.conversationfind.HistorySearchHit
import si.goat.mobile.features.threadboard.BoardRescueClient
import si.goat.mobile.features.threadboard.ThreadBoardClient
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Optional Wave 11F host bindings mounted by [ThreadDetailScreen] per
 * `docs/design/devlog/2026-12-19-wave11f-android-parity4.md` (N5-201).
 *
 * Every client defaults to `null` until the Android host transport attaches real bindings
 * (no placeholder clients): when a client is `null`, its surface stays hidden.
 */
data class ThreadWave11FHooks(
    val historySearchClient: HistorySearchClient? = null,
    val onOpenHistoryHit: ((HistorySearchHit, String) -> Unit)? = null,
    val boardClient: ThreadBoardClient? = null,
    val boardRescueClient: BoardRescueClient? = null,
    val boardActiveRunIds: Map<String, String> = emptyMap(),
    val boardForceStopAllowed: Boolean = false,
    val boardThreadForceStopSupported: Boolean = false,
    val onOpenThread: ((String) -> Unit)? = null,
) {
    companion object {
        val None = ThreadWave11FHooks()

        /**
         * Wires thread navigation for Wave 11F sheets (`HistorySearchSheet`, `ThreadBoardSheet`
         * Manage live work) through [navigator], gated on `navigator.canOpen(GoatRouteName.Thread)`.
         */
        fun routed(
            navigator: GoatNavigator,
            environmentId: String,
            historySearchClient: HistorySearchClient? = null,
            boardClient: ThreadBoardClient? = null,
            boardRescueClient: BoardRescueClient? = null,
        ): ThreadWave11FHooks {
            val canOpenThread = environmentId.isNotBlank() && navigator.canOpen(GoatRouteName.Thread)
            return ThreadWave11FHooks(
                historySearchClient = historySearchClient,
                boardClient = boardClient,
                boardRescueClient = boardRescueClient,
                onOpenThread = if (canOpenThread) {
                    { targetThreadId ->
                        navigator.navigate(
                            GoatRoute.Thread(
                                GoatThreadTarget.Existing(
                                    GoatThreadRef(environmentId, targetThreadId),
                                ),
                            ),
                        )
                    }
                } else {
                    null
                },
            )
        }
    }
}
