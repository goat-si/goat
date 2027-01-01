import Foundation
import Observation
import os

/// A tab-bar slot of the workspace: the four RN tabs plus the hidden Settings tab
/// (`NATIVE_WORKSPACE_TAB_SLOTS`, `workspace-tabs-state.ts:236-242`).
public enum WorkspaceSlot: Hashable, Sendable {
    case tab(WorkspaceTab)
    case settings
}

/// A sheet or full-screen modal on top of the workspace. Card routes pushed while it is up go on its own
/// stack, the way react-native-screens nests pushes inside a presented modal.
public struct GoatPresentedLayer: Identifiable, Hashable, Sendable {
    public let id: UUID
    /// Replaced in place when a link refills the open form (RN `REPLACE_PARAMS`), so the sheet stays presented.
    public internal(set) var root: GoatRoute
    public var path: [GoatRoute]

    init(root: GoatRoute) {
        self.id = UUID()
        self.root = root
        self.path = []
    }
}

/// Side effects the navigator triggers, injectable for tests.
public struct GoatNavigatorEffects: Sendable {
    /// RN `Keyboard.dismiss()` before a tab change (`useSelectWorkspaceTab.ts:31-34`).
    public var dismissKeyboard: @MainActor @Sendable () -> Void
    /// RN `Haptics.selectionAsync()` on a dock tab change or composer tap (`WorkspaceMuseDock.tsx:154-181`).
    public var selectionHaptic: @MainActor @Sendable () -> Void

    public init(dismissKeyboard: @escaping @MainActor @Sendable () -> Void, selectionHaptic: @escaping @MainActor @Sendable () -> Void) {
        self.dismissKeyboard = dismissKeyboard
        self.selectionHaptic = selectionHaptic
    }

    public static var none: GoatNavigatorEffects { GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}) }
}

/// The one navigation object of the app, in the SwiftUI environment as `@Environment(GoatNavigator.self)`.
///
/// It mirrors RN's root stack (`Stack.tsx`): the workspace (`Home`) at the root with its selected tab, the
/// hidden Settings tab, the card routes pushed above it (`path`; on iPad these fill the detail column), and
/// sheet or full-screen layers on top (`presentations`). Every route opens with the presentation RN declares
/// for its name (`GoatRouteName.presentation`).
@MainActor
@Observable
public final class GoatNavigator {
    public let registry: GoatDestinationRegistry
    @ObservationIgnored public var effects: GoatNavigatorEffects
    /// Called when a route has no registered screen. Default: log a fault, then `assertionFailure`.
    @ObservationIgnored public var onUnregisteredRoute: @MainActor (GoatRoute) -> Void

    /// RN default tab is Bots (`workspace-tabs-state.ts:51-52`); neither app stores the last tab.
    public private(set) var selectedTab: WorkspaceTab = .bots
    /// RN `settingsOpen`: the Settings list replaces the selected tab's and the dock shows no selection.
    public private(set) var isSettingsOpen = false
    /// Slots visited this session. Their views stay mounted so scroll and search survive a tab switch
    /// (RN `RetainedWorkspaceTab`, `WorkspaceNativeTabs.ios.tsx:76-79,141-143`).
    public private(set) var mountedSlots: [WorkspaceSlot] = [.tab(.bots)]
    /// Card routes above the workspace. On iPad split these fill the detail column.
    public var path: [GoatRoute] = [] {
        didSet {
            // A stack pop the NavigationStack binding writes is refused while a guarded route would go.
            if removesGuardedRoute(path: path, presentations: presentations, from: oldValue, presentations) {
                path = oldValue
                return
            }
            rememberDetail()
        }
    }
    public var presentations: [GoatPresentedLayer] = [] {
        didSet {
            if removesGuardedRoute(path: path, presentations: presentations, from: path, oldValue) {
                presentations = oldValue
            }
        }
    }
    /// RN `beforeRemove` (`NewTaskContextPickerScreens.tsx:430-460`): returns true for a route that must stay
    /// on screen right now (a branch checkout in flight). Every navigation that would drop such a route from the
    /// root path or any presented stack is refused as a whole, before any state changes.
    @ObservationIgnored public var removalGuard: (@MainActor (GoatRoute) -> Bool)?
    /// Screens that store something before their page goes (`askBeforeLeaving`).
    @ObservationIgnored var leaveChecks: [GoatLeaveCheck] = []

    /// The forms on screen, the one on top last.
    private(set) var unsavedForms: [GoatUnsavedForm] = []

    func keep(_ form: GoatUnsavedForm) {
        release(form)
        unsavedForms.append(form)
    }

    func release(_ form: GoatUnsavedForm) { unsavedForms.removeAll { $0 === form } }
    /// The URL schemes `open(url:)` takes: the ones this build registers (`GoatDeepLink.appSchemes`).
    @ObservationIgnored public var linkSchemes: Set<String> = GoatDeepLink.appSchemes
    /// Receives `goat2://new?prompt=...` links (RN `usePromptLinkResolver`). Links that arrive before a handler is
    /// installed wait in `pendingPromptLink` and are delivered when it is set.
    @ObservationIgnored public var promptLinkHandler: (@MainActor (Result<NewThreadLink, PromptLinkError>) -> Void)? {
        didSet { deliverPendingPromptLink() }
    }
    @ObservationIgnored public internal(set) var pendingPromptLink: Result<NewThreadLink, PromptLinkError>?
    /// Why the last tapped link opened nothing, shown over the topmost layer until it is dismissed.
    public var linkAlert: GoatLinkAlert?
    /// Closes sheets that screens present by themselves and then runs the closure (`GoatLocalSheetsAnchor`). Nil in a
    /// navigator without a window.
    @ObservationIgnored var closeLocalSheets: (@MainActor (_ then: @escaping @MainActor () -> Void) -> GoatLocalSheetsAnswer)?
    /// True when the window shows the workspace in columns (iPad split). Set by the shell from its layout rule.
    public var usesColumns = false
    /// Tells a bot's own conversation from other threads. Every way to open a thread asks it first.
    @ObservationIgnored weak var botThreads: (any BotThreadRouting)?
    /// The Settings page the Settings tab opens beside its list in columns when it has none remembered
    /// (RN `DEFAULT_SETTINGS_PAGE`, `workspace-tab-navigation.ts:18`).
    public let defaultSettingsPage: GoatRoute = .settingsPage(.settingsEnvironments, .none)

    private var rememberedThreadsDetail: GoatRoute?
    private var rememberedSettingsPage: GoatRoute?

    private static let logger = Logger(subsystem: "app.goat.mobile", category: "navigation")

    public init(
        registry: GoatDestinationRegistry,
        effects: GoatNavigatorEffects = .platformDefault,
        onUnregisteredRoute: (@MainActor (GoatRoute) -> Void)? = nil
    ) {
        self.registry = registry
        self.effects = effects
        self.onUnregisteredRoute = onUnregisteredRoute ?? { route in
            GoatNavigator.logger.fault("No native screen is registered for RN route \(route.name.rawValue, privacy: .public)")
            assertionFailure("No native screen is registered for RN route \(route.name.rawValue)")
        }
    }

    public var activeSlot: WorkspaceSlot {
        isSettingsOpen ? .settings : .tab(selectedTab)
    }

    public func isMounted(_ slot: WorkspaceSlot) -> Bool {
        mountedSlots.contains(slot)
    }

    /// Whether this route name has a registered screen. Entry points RN shows only when their screen exists
    /// (account menu rows) read this.
    public func canOpen(_ name: GoatRouteName) -> Bool {
        registry.isRegistered(name)
    }

    // MARK: - Opening routes

    /// RN `navigation.navigate(name, params)`: opens the route with its declared presentation. Cards push on
    /// the topmost stack; sheets and full-screen modals present a new layer. Returns `false` (and reports
    /// through `onUnregisteredRoute`) when no screen draws the route.
    @discardableResult
    public func navigate(_ route: GoatRoute) -> Bool {
        openBotChat(insteadOf: route, .linked) ?? push(route)
    }

    /// `navigate` for the route as it is.
    func push(_ route: GoatRoute) -> Bool {
        guard ensureDrawable(route) else { return false }
        // The second tap of a double tap.
        if shownPage == route { return true }
        switch route.presentation {
        case .card:
            // RN `navigate` (React Navigation 7.5) updates the focused screen of the same name in place; the open file at
            // another line takes its own place and scrolls (P14B-02). Other files push, as RN's folder screen does.
            if replacesFocusedFile(with: route) { return true }
            if presentations.isEmpty {
                path.append(route)
            } else {
                presentations[presentations.count - 1].path.append(route)
            }
        case .formSheet, .fullScreenModal:
            presentations.append(GoatPresentedLayer(root: route))
        }
        return true
    }

    private func replacesFocusedFile(with route: GoatRoute) -> Bool {
        guard case .threadFile = route else { return false }
        if presentations.isEmpty {
            guard let top = path.last, top.screenIdentity == route.screenIdentity else { return false }
            path[path.count - 1] = route
        } else {
            let layer = presentations.count - 1
            guard let top = presentations[layer].path.last, top.screenIdentity == route.screenIdentity else { return false }
            presentations[layer].path[presentations[layer].path.count - 1] = route
        }
        return true
    }

    /// RN `selectWorkspaceDetail` (`AdaptiveWorkspaceLayout.tsx:478-499`): makes the route the workspace page
    /// (phone: the one card above the tabs; iPad: the detail column) and selects the tab it belongs to.
    @discardableResult
    public func selectDetail(_ route: GoatRoute) -> Bool {
        if let opened = openBotChat(insteadOf: route, .root) { return opened }
        guard ensureDrawable(route) else { return false }
        guard !removesGuardedRoute(path: [route], presentations: [], from: path, presentations) else { return false }
        let tab = Self.workspaceTab(of: route.name)
        // RN `workspaceDetailState` rebuilds the root stack as Home + the page, so open sheets close
        // (`workspace-detail-selection.ts:220-236`).
        presentations = []
        isSettingsOpen = false
        selectedTab = tab
        mount(.tab(tab))
        path = [route]
        return true
    }

    /// Opens a thread route while preserving an originating `.goatBot` screen on iPhone (`!usesColumns`),
    /// so tapping `< Back` or interactive swipe-back returns directly to the originating Bot Chat instead
    /// of switching to the Threads tab. Falls back to `selectDetail` on iPad split columns and outside `.goatBot`.
    @discardableResult
    public func openThreadPreservingBotOrigin(_ route: GoatRoute) -> Bool {
        let isInBotChat = !usesColumns && path.contains { $0.name == .goatBot }
        if let opened = openBotChat(insteadOf: route, isInBotChat ? .linked : .root, closingSheets: true) { return opened }
        guard !usesColumns,
              route.name == .thread,
              path.contains(where: { $0.name == .goatBot }) else {
            return selectDetail(route)
        }
        guard ensureDrawable(route) else { return false }
        if !presentations.isEmpty {
            guard !removesGuardedRoute(path: path, presentations: [], from: path, presentations) else { return false }
            presentations = []
        }
        if path.last == route { return true }
        if path.count >= 2, path[path.count - 2] == route {
            path.removeLast()
            return true
        }
        isSettingsOpen = false
        return navigate(route)
    }

    /// Opens a Settings page (`settings-navigation.ts:121-127`).
    /// When `returnToOriginTab` is true on iPhone (`!usesColumns && !isSettingsOpen`, e.g. from the
    /// account drawer `Library -> G -> Devices`), keeps the originating tab as the root of the
    /// NavigationStack so `< Back` and interactive swipe-back return directly to that tab instead of
    /// jumping into Settings. Otherwise mounts the Settings tab underneath (default RN behavior & iPad split).
    @discardableResult
    public func openSettings(_ page: GoatRoute, returnToOriginTab: Bool = false) -> Bool {
        precondition(page.name.isSettingsPage, "openSettings takes a Settings page, got \(page.name.rawValue)")
        guard ensureDrawable(page) else { return false }
        guard !removesGuardedRoute(path: [page], presentations: [], from: path, presentations) else { return false }
        presentations = []
        if !returnToOriginTab || usesColumns || isSettingsOpen {
            isSettingsOpen = true
            mount(.settings)
        }
        path = [page]
        return true
    }

    // MARK: - Tabs

    /// RN `useSelectWorkspaceTab` for one of the four tabs. Dismisses the keyboard, closes Settings, and
    /// resets the stack to the workspace; in columns Threads reopens the thread it last showed
    /// (`workspace-tab-navigation.ts:186-210`). Returns `false` when the tab was already showing.
    @discardableResult
    public func selectTab(_ tab: WorkspaceTab) -> Bool {
        showTab(tab, force: false)
    }

    /// `force` reapplies the selection even when the tab already shows (links reset the stack).
    @discardableResult
    func showTab(_ tab: WorkspaceTab, force: Bool) -> Bool {
        guard force || isSettingsOpen || selectedTab != tab else { return false }
        guard !removesGuardedRoute(path: [], presentations: presentations, from: path, presentations) else { return false }
        effects.dismissKeyboard()
        isSettingsOpen = false
        selectedTab = tab
        mount(.tab(tab))
        if usesColumns, tab == .threads, let remembered = rememberedThreadsDetail, registry.canDraw(remembered), !isBotChat(remembered) {
            path = [remembered]
        } else {
            path = []
        }
        return true
    }

    /// RN `selectTab("settings")`: the account menu's Settings row and the iPad tab bar's Settings item select
    /// the Settings tab in place (`AccountMenuPopover.tsx:206-212`). In columns its detail shows the
    /// remembered page, else the default page when that screen exists, else the empty detail.
    @discardableResult
    public func selectSettingsTab() -> Bool {
        showSettingsTab(force: false)
    }

    @discardableResult
    func showSettingsTab(force: Bool) -> Bool {
        guard ensureDrawable(.settings) else { return false }
        guard force || !isSettingsOpen else { return false }
        guard !removesGuardedRoute(path: [], presentations: presentations, from: path, presentations) else { return false }
        effects.dismissKeyboard()
        isSettingsOpen = true
        mount(.settings)
        let remembered = rememberedSettingsPage.flatMap { registry.canDraw($0) ? $0 : nil }
        if usesColumns, let page = remembered ?? defaultSettingsPageIfDrawable {
            path = [page]
        } else {
            path = []
        }
        return true
    }

    /// A tap on a dock tab (`WorkspaceMuseDock.tsx:172-181`): a re-tap of the selected tab does nothing,
    /// a change fires the selection haptic first.
    public func dockSelect(_ tab: WorkspaceTab) {
        guard isSettingsOpen || selectedTab != tab else { return }
        effects.selectionHaptic()
        selectTab(tab)
    }

    // MARK: - Back and dismiss

    /// Back: pops the topmost stack, or dismisses the top layer when its stack is at its root.
    public func goBack() {
        if let last = presentations.indices.last {
            if presentations[last].path.isEmpty {
                presentations.removeLast()
            } else {
                presentations[last].path.removeLast()
            }
        } else if !path.isEmpty {
            path.removeLast()
        }
    }

    /// Dismisses the topmost sheet or full-screen modal with everything pushed inside it.
    public func dismissPresentation() {
        if !presentations.isEmpty {
            presentations.removeLast()
        }
    }

    /// Leaves the page of a computer that was just removed for the Machines list: the one it was opened from, or a new one in
    /// place of the stack, whose other pages can belong to that computer too (its Memory page opens this page).
    /// False when the page is not on this stack.
    func closeMachinePage(environmentID: String) -> Bool {
        guard let page = path.firstIndex(of: .settingsEnvironmentDetail(environmentId: environmentID)) else { return false }
        let list = path[..<page].lastIndex { $0.name == .settingsEnvironments }
        path = list.map { Array(path[...$0]) } ?? [.settingsPage(.settingsEnvironments, .none)]
        return true
    }

    public func popToWorkspace() {
        guard !removesGuardedRoute(path: [], presentations: [], from: path, presentations) else { return }
        presentations = []
        path = []
    }

    // MARK: - Helpers

    /// RN `workspaceTabOf` (`workspace-tabs-state.ts:45-50`): the list a workspace page belongs to.
    public static func workspaceTab(of name: GoatRouteName) -> WorkspaceTab {
        switch name {
        case .goatBot: return .bots
        case .decisions: return .inbox
        default: return .threads
        }
    }

    private var defaultSettingsPageIfDrawable: GoatRoute? {
        registry.canDraw(defaultSettingsPage) ? defaultSettingsPage : nil
    }

    private func ensureDrawable(_ route: GoatRoute) -> Bool {
        if registry.canDraw(route) { return true }
        // A previously valid Memory link can lose its host grant between display and selection.
        if route.name == .settingsMemory && registry.isRegistered(.settingsMemory) { return false }
        onUnregisteredRoute(route)
        return false
    }

    private func mount(_ slot: WorkspaceSlot) {
        if !mountedSlots.contains(slot) {
            mountedSlots.append(slot)
        }
    }

    /// Forgets a remembered workspace page that no longer exists, so its tab does not reopen it. RN reopens a draft only
    /// while its draft store still holds it (`workspace-tab-navigation.ts:148-161`); a discarded draft is gone (P16N-01).
    public func forgetRemembered(where matches: (GoatRoute) -> Bool) {
        if let remembered = rememberedThreadsDetail, matches(remembered) { rememberedThreadsDetail = nil }
    }

    private func rememberDetail() {
        guard let first = path.first else { return }
        if isSettingsOpen {
            // Project overview is not remembered: its project scope resets when Settings closes
            // (`workspace-tab-navigation.ts:21-30`).
            if first.name.isSettingsPage && first.name != .settingsProjectOverview { rememberedSettingsPage = first }
        } else if first.name == .thread {
            rememberedThreadsDetail = first
        }
    }
}

extension GoatNavigator {
    /// Opens a linked thread: stays if already active, pops if immediately below, or pushes so Back returns here.
    /// Closes any locally presented sheet (such as a subagent transcript) before navigating.
    @discardableResult
    public func openLinkedThread(_ ref: GoatThreadRef) -> Bool {
        aboveLocalSheets { $0.showLinkedThread(ref) }
    }

    private func showLinkedThread(_ ref: GoatThreadRef) -> Bool {
        let target = GoatRoute.thread(.existing(ref))
        if let opened = openBotChat(insteadOf: target, .linked) { return opened }
        if path.last == target { return true }
        if path.count >= 2, path[path.count - 2] == target {
            path.removeLast()
            return true
        }
        return navigate(target)
    }
}
