package si.goat.mobile.features.threads.list

import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** Opens a thread, which also reads it: a mark the person put on it ends here. */
internal fun openThreadViaNavigatorOrCallback(
    navigator: GoatNavigator,
    environmentId: String,
    threadId: String,
    fallback: (String) -> Unit,
) {
    ManualUnreadThreads.clear(environmentId, threadId)
    val route = GoatRoute.Thread(
        GoatThreadTarget.Existing(GoatThreadRef(environmentId = environmentId, threadId = threadId)),
    )
    if (navigator.canDraw(route)) {
        navigator.selectDetail(route)
    } else {
        fallback(threadId)
    }
}

/** A row listed for a message opens its thread at that message (RN HomeScreen.tsx:546-557). Call it before the thread opens. */
internal fun ThreadListV2Entry.ThreadRow.requestMessageJump() {
    searchMessageId?.let { ThreadPendingJumps.request(rawThreadIdOf(thread.id), it) }
}

internal fun resolveNewTerminalAction(
    navigator: GoatNavigator,
    explicitOnNewTerminal: (() -> Unit)?,
    defaultEnvironmentId: String,
): (() -> Unit)? {
    if (explicitOnNewTerminal != null) return explicitOnNewTerminal
    val route = GoatRoute.ThreadTerminal(
        ref = GoatThreadRef(environmentId = defaultEnvironmentId, threadId = ""),
        terminal = GoatTerminalTarget.New,
    )
    return if (navigator.canDraw(route)) {
        { navigator.navigate(route) }
    } else {
        null
    }
}

internal fun resolveOpenTerminalAction(
    navigator: GoatNavigator,
): ((ThreadsTerminalSummary) -> Unit)? {
    if (!navigator.canOpen(GoatRouteName.ThreadTerminal)) return null
    return { summary ->
        val route = GoatRoute.ThreadTerminal(
            ref = GoatThreadRef(environmentId = summary.environmentId, threadId = summary.threadId),
            terminal = GoatTerminalTarget.Existing(terminalId = summary.sessionId),
        )
        if (navigator.canDraw(route)) {
            navigator.navigate(route)
        }
    }
}

internal fun GoatNavigator.openEnvironmentsSettings(): Boolean {
    val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments) ?: return false
    return if (canOpen(GoatRouteName.Settings)) openSettings(page) else navigate(page)
}
