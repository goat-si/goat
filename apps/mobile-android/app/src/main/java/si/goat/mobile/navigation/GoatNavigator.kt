package si.goat.mobile.navigation

import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import si.goat.mobile.BuildConfig

/** Side effects the navigator triggers, injectable for tests. */
class GoatNavigatorEffects(
    /** RN `Keyboard.dismiss()` before a tab change or a detail selection (useSelectWorkspaceTab.ts:32). */
    val dismissKeyboard: () -> Unit = {},
) {
    companion object {
        val None = GoatNavigatorEffects()
    }
}

/** The navigator of the running shell, for screens that open routes. */
val LocalGoatNavigator = staticCompositionLocalOf<GoatNavigator> {
    error("No GoatNavigator: wrap the content in GoatNavigationHost")
}

/**
 * The one navigation object of the app. It mirrors RN's Android root stack (`Stack.tsx`): the workspace
 * (`Home`) at the bottom with its selected tab, and every route above it in one stack, sheets and
 * full-screen modals included, the way react-native-screens stacks them on Android. Each route opens with
 * the presentation RN declares for its name ([GoatRouteName.presentation]). Method names follow the iOS
 * `GoatNavigator`.
 */
class GoatNavigator(
    val state: GoatNavigationState,
    val registry: GoatDestinationRegistry,
    var effects: GoatNavigatorEffects = GoatNavigatorEffects.None,
    /** Called when a route has no registered screen. Default: log, and throw in debug builds. */
    var onUnregisteredRoute: (GoatRoute) -> Unit = ::reportUnregisteredRoute,
) {
    val selectedTab: WorkspaceTab get() = state.selectedTab
    val stack: List<GoatStackEntry> get() = state.stack
    val topRoute: GoatRoute? get() = state.stack.lastOrNull()?.route

    /**
     * RN `androidWorkspaceSettingsOpen` (android-workspace-tabs.ts:30-37): the Settings list is on the stack
     * and the topmost workspace or Settings route is a Settings route.
     */
    val isSettingsOpen: Boolean
        get() {
            val names = stack.map { it.route.name }.filter { it in WORKSPACE_PAGES || it.isSettingsRoute }
            return GoatRouteName.Settings in names && names.last().isSettingsRoute
        }

    /** Whether a screen is registered for the name. Entry points RN shows only when their screen exists read it. */
    fun canOpen(name: GoatRouteName): Boolean = registry.isRegistered(name)

    fun canDraw(route: GoatRoute): Boolean = registry.canDraw(route)

    // Opening routes

    /**
     * React Navigation 7 `navigate` (StackRouter NAVIGATE): a route with the focused route's name updates
     * that route's params; any other name is pushed. False (and [onUnregisteredRoute]) when no screen draws it.
     */
    fun navigate(route: GoatRoute): Boolean {
        botChatFor(route)?.let { return showBotChat(it, route.linkedPrompt) }
        if (!ensureDrawable(route)) return false
        val top = stack.lastOrNull()
        if (top != null && top.route.name == route.name) {
            if (top.route != route) state.setStack(stack.dropLast(1) + top.copy(route = route))
        } else {
            state.setStack(stack + state.entry(route))
        }
        return true
    }

    /** RN `StackActions.push`: a new entry, so Back returns to a same-name route below it. The page already on top stays, as in a double tap. */
    fun push(route: GoatRoute): Boolean {
        botChatFor(route)?.let { return showBotChat(it, route.linkedPrompt) }
        if (!ensureDrawable(route)) return false
        if (topRoute != route) state.setStack(stack + state.entry(route))
        return true
    }

    /** RN `StackActions.replace`: the topmost route becomes [route] with a new entry. */
    fun replace(route: GoatRoute): Boolean {
        check(stack.isNotEmpty()) { "replace needs a route above Home" }
        botChatFor(route)?.let { chat ->
            requestBotChat(chat, route.linkedPrompt)
            val below = stack.dropLast(1)
            state.setStack(if (below.lastOrNull()?.route?.shows(chat) == true) below else below + state.entry(chat.route))
            return true
        }
        if (!ensureDrawable(route)) return false
        state.setStack(stack.dropLast(1) + state.entry(route))
        return true
    }

    /**
     * RN `selectWorkspaceDetail` (workspace-detail-selection.ts:43-56, 216-236): the stack becomes the detail
     * alone (plus [sheet], the reviewers sheet RN opens over a pull request). The route already showing it,
     * or else the current workspace page of the same kind, keeps its entry. The tab becomes the detail's list.
     */
    fun selectDetail(route: GoatRoute, sheet: GoatRoute? = null): Boolean {
        require(route.name in WORKSPACE_PAGES) { "selectDetail takes GoatBot, Thread or PullRequest, got ${route.name}" }
        botChatFor(route)?.let { chat ->
            requestBotChat(chat, route.linkedPrompt)
            return selectDetail(chat.route, sheet)
        }
        if (!ensureDrawable(route)) return false
        if (sheet != null && !ensureDrawable(sheet)) return false
        effects.dismissKeyboard()
        val workspace = splitAtFirstOverlay().first
        val page = workspace.firstOrNull { it.route.name != GoatRouteName.Settings }
        val reused = workspace.lastOrNull { showsDetail(it.route, route) }
            ?: page?.takeIf { it.route.name == route.name }
        state.selectedTab = workspaceTab(route.name)
        state.setStack(listOfNotNull(reused?.copy(route = route) ?: state.entry(route), sheet?.let(state::entry)))
        return true
    }

    /**
     * RN `openSettings(navigation, page)` (settings-navigation.ts:73-92, 113-119): the stack becomes the
     * Settings list with [page] above it. The list and an identical open page keep their entries.
     */
    fun openSettings(page: GoatRoute): Boolean {
        require(page.name.isSettingsPage) { "openSettings takes a Settings page, got ${page.name}" }
        if (!ensureDrawable(GoatRoute.Settings) || !ensureDrawable(page)) return false
        val list = stack.firstOrNull { it.route.name == GoatRouteName.Settings } ?: state.entry(GoatRoute.Settings)
        val current = stack.firstOrNull { it.route == page } ?: state.entry(page)
        state.setStack(listOf(list, current))
        return true
    }

    // Bot chats

    /**
     * The bot whose own chat [route] is. Every way of opening a route asks this first, so such a thread opens as Bot Chat from
     * anywhere. Null for any other thread, and in an app without Bot Chat.
     */
    private fun botChatFor(route: GoatRoute): BotChatTarget? {
        val ref = (route as? GoatRoute.Thread)?.threadRef ?: return null
        return if (canOpen(GoatRouteName.GoatBot)) state.botChatOf(ref) else null
    }

    fun opensAsBotChat(ref: GoatThreadRef): Boolean = botChatFor(GoatRoute.Thread(GoatThreadTarget.Existing(ref))) != null

    /** Opens a bot's chat over the page that names it, so Back returns there. A chat right below that page is returned to. */
    fun openBotChat(chat: BotChatTarget): Boolean = ensureDrawable(chat.route) && showBotChat(chat, prompt = null)

    /**
     * Opens a thread that a page over the lists names. It becomes the only page, as RN does it, but a bot's chat opens over the page.
     */
    fun openLinkedThread(route: GoatRoute.Thread): Boolean = if (botChatFor(route) != null) push(route) else selectDetail(route)

    private fun showBotChat(chat: BotChatTarget, prompt: String?): Boolean {
        requestBotChat(chat, prompt)
        val entries = stack
        when {
            entries.lastOrNull()?.route?.shows(chat) == true -> Unit
            entries.getOrNull(entries.lastIndex - 1)?.route?.shows(chat) == true -> state.setStack(entries.dropLast(1))
            else -> state.setStack(entries + state.entry(chat.route))
        }
        return true
    }

    private fun requestBotChat(chat: BotChatTarget, prompt: String?) {
        state.botChatRequest = BotChatRequest(chat, prompt).takeIf { chat.threadId != null || prompt != null }
    }

    /** The page a link opened as a thread. Its key alone is not enough: the next thread of the list can take it over. */
    private var linkedPage: GoatStackEntry? by mutableStateOf(null)

    /** The thread on top that a link opened, while it may still turn out to be a bot's own chat. */
    val linkedThread: GoatThreadRef?
        get() = stack.lastOrNull()?.takeIf { it == linkedPage }?.route?.let { it as? GoatRoute.Thread }?.threadRef

    /**
     * Shows the bot's chat in place of the thread a link opened before this phone knew its bots, as after a notification that
     * started the app. A thread the person has left or put something over stays.
     */
    fun followBotChat() {
        val entry = stack.lastOrNull()?.takeIf { it == linkedPage } ?: return
        val chat = botChatFor(entry.route) ?: return
        linkedPage = null
        requestBotChat(chat, entry.route.linkedPrompt)
        if (stack.size == 1 && state.selectedTab == WorkspaceTab.THREADS) state.selectedTab = WorkspaceTab.BOTS
        state.setStack(stack.dropLast(1) + state.entry(chat.route))
    }

    // Tabs

    /**
     * RN `useSelectWorkspaceTab` without columns (useSelectWorkspaceTab.ts:14-37,
     * workspace-tab-navigation.ts:224-247): dismisses the keyboard, drops the workspace pages and Settings,
     * keeps everything from the first sheet or modal upward, and selects the tab. False when neither the
     * stack nor the tab changed.
     */
    fun selectTab(tab: WorkspaceTab): Boolean {
        effects.dismissKeyboard()
        val overlays = splitAtFirstOverlay().second
        val changed = overlays != stack || tab != state.selectedTab
        state.setStack(overlays)
        state.selectedTab = tab
        return changed
    }

    /**
     * RN `selectTab("settings")` on Android, the rail's Settings destination
     * (android-workspace-tabs.ts:21-28): the Settings list over Home, with the overlays kept.
     */
    fun selectSettingsTab(): Boolean {
        if (!ensureDrawable(GoatRoute.Settings)) return false
        effects.dismissKeyboard()
        val (workspace, overlays) = splitAtFirstOverlay()
        val list = workspace.firstOrNull { it.route.name == GoatRouteName.Settings } ?: state.entry(GoatRoute.Settings)
        val next = listOf(list) + overlays
        val changed = next != stack
        state.setStack(next)
        return changed
    }

    // Back and dismiss

    /** Back: pops the topmost route. False at Home, where the shell's tab rule applies. */
    fun goBack(): Boolean {
        if (stack.isEmpty()) return false
        state.setStack(stack.dropLast(1))
        return true
    }

    /** Removes the topmost sheet or full-screen modal with everything pushed above it. */
    fun dismissPresentation(): Boolean {
        val index = stack.indexOfLast { it.route.presentation.isModal }
        if (index < 0) return false
        state.setStack(stack.take(index))
        return true
    }

    /** Removes one entry and everything pushed above it: a sheet dragged or tapped away. */
    fun dismissEntry(key: Long) {
        val index = stack.indexOfFirst { it.key == key }
        if (index >= 0) state.setStack(stack.take(index))
    }

    /** The forms on screen, the one on top last. */
    internal val unsavedForms = mutableStateListOf<UnsavedForm>()

    /** [GoatBeforeRemove] guards by entry key. */
    internal val beforeRemoveGuards = HashMap<Long, () -> Boolean>()

    /** True when the screen of entry [key] kept it on the stack (RN `beforeRemove` with `preventDefault`). */
    fun removalBlocked(key: Long): Boolean = beforeRemoveGuards[key]?.invoke() == true

    /** Leaves the page of a machine that was just removed for the list of machines, also when a link opened the page. */
    fun leaveRemovedMachine() {
        val below = stack.dropLast(1)
        val list = below.indexOfLast { it.route.name == GoatRouteName.SettingsEnvironments }
        if (list >= 0) return state.setStack(below.take(list + 1))
        val machines = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments)?.takeIf(registry::canDraw)
        state.setStack(if (machines == null) below else below + state.entry(machines))
    }

    fun popToWorkspace() {
        state.setStack(emptyList())
    }

    /** The id this phone knows a machine by, or null while it knows no such machine. */
    var machineOf: (String) -> String? = { it }

    /** The page a link opened for a machine this phone does not know yet, and the link. */
    private var linked: Triple<Long, GoatRoute, String>? by mutableStateOf(null)

    /** Whether [followMachineIds] still has something to do. */
    val awaitsMachine: Boolean get() = linked != null

    internal fun rememberLink(url: String, route: GoatRoute?) {
        val top = stack.lastOrNull()
        linkedPage = top?.takeIf { route is GoatRoute.Thread && it.route == route }
        var unknown = false
        urlWithMachines(url) { id -> machineOf(id).also { if (it == null) unknown = true } }
        linked = if (unknown && top != null && route != null && top.route == route) Triple(top.key, route, url) else null
    }

    /** Moves the page a link opened to the machine its id turned out to be. A page the person changed since stays. */
    fun followMachineIds() {
        val (key, route, url) = linked ?: return
        if (stack.none { it.key == key && it.route == route }) { linked = null; return }
        val known = urlWithMachines(url, machineOf)
        if (known == url) return
        linked = null
        val moved = GoatDeepLink.parseAppLink(known)?.singleRoute()?.takeIf(::canDraw) ?: return
        state.setStack(stack.map { if (it.key == key) it.copy(route = moved) else it })
        linkedPage = linkedPage?.let { page -> if (page.key == key) page.copy(route = moved) else page }
    }

    // Helpers

    /** RN `workspaceRoutesOf` (workspace-overlay-routes.ts:62-71): pages, then the first overlay and above. */
    internal fun splitAtFirstOverlay(): kotlin.Pair<List<GoatStackEntry>, List<GoatStackEntry>> {
        val first = stack.indexOfFirst { it.route.name.isWorkspaceOverlay }
        return if (first < 0) stack to emptyList() else stack.take(first) to stack.drop(first)
    }

    internal fun ensureDrawable(route: GoatRoute): Boolean {
        if (registry.canDraw(route)) return true
        onUnregisteredRoute(route)
        return false
    }

    companion object {
        /** The workspace pages a list row selects (`WORKSPACE_ROUTES` minus Home, android-workspace-tabs.ts:19). */
        val WORKSPACE_PAGES: Set<GoatRouteName> =
            setOf(GoatRouteName.Thread, GoatRouteName.PullRequest, GoatRouteName.GoatBot)

        /** RN `workspaceTabOf` (workspace-tabs-state.ts:45-49): the list a workspace page belongs to. */
        fun workspaceTab(name: GoatRouteName): WorkspaceTab = when (name) {
            GoatRouteName.GoatBot -> WorkspaceTab.BOTS
            GoatRouteName.Decisions -> WorkspaceTab.INBOX
            else -> WorkspaceTab.THREADS
        }

        /** RN `showsDetail` identity (workspace-detail-selection.ts:58-70). */
        internal fun showsDetail(current: GoatRoute, target: GoatRoute): Boolean = when {
            current is GoatRoute.Thread && target is GoatRoute.Thread -> current.threadRef == target.threadRef
            current is GoatRoute.GoatBot && target is GoatRoute.GoatBot ->
                current.botId == target.botId && current.rosterEnvironmentId == target.rosterEnvironmentId
            current is GoatRoute.PullRequest && target is GoatRoute.PullRequest -> current == target
            else -> false
        }
    }
}

private val BotChatTarget.route get() = GoatRoute.GoatBot(botId, environmentId)

/** A route without a bot id shows the GOAT of its computer. Without a computer either, it could be any computer's. */
private fun GoatRoute.shows(chat: BotChatTarget): Boolean = this is GoatRoute.GoatBot &&
    rosterEnvironmentId == chat.environmentId && (botId == chat.botId || (botId == null && rosterEnvironmentId != null && chat.isMain))

private val GoatRoute.linkedPrompt: String? get() = (this as? GoatRoute.Thread)?.prompt

private fun reportUnregisteredRoute(route: GoatRoute) {
    val message = "No native screen is registered for RN route ${route.name.rnName}"
    Log.e("GoatNavigator", message)
    if (BuildConfig.DEBUG) throw IllegalStateException(message)
}
