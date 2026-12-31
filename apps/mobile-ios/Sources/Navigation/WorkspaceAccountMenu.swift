import Foundation

/// Rows of RN `AccountMenuPopover` in RN order (`AccountMenuPopover.tsx:294-345`).
public enum AccountMenuItem: String, CaseIterable, Identifiable, Sendable {
    case account
    case pairedHosts
    case pullRequests
    case mediaStudio
    case usage
    case settings
    case pairMachine

    public enum Group: Sendable, Equatable {
        case primary
        case secondary
    }

    public var id: String { rawValue }

    public var title: String {
        localizedTitle(locale: GoatL10n.activeLocale)
    }

    public func localizedTitle(locale: Locale) -> String {
        switch self {
        case .account:
            return GoatL10n.string(.settingsAccount, locale: locale)
        case .pairedHosts:
            return GoatL10n.isKoreanLocale(locale)
                ? GoatL10n.string(.machinesTitle, locale: locale)
                : GoatL10n.sourceText("Paired hosts", locale: locale)
        case .pullRequests:
            return GoatL10n.string(.prTitle, locale: locale)
        case .mediaStudio:
            return GoatL10n.string(.mediaStudioTitle, locale: locale)
        case .usage:
            return GoatL10n.string(.usageTitle, locale: locale)
        case .settings:
            return GoatL10n.string(.settingsTitle, locale: locale)
        case .pairMachine:
            return GoatL10n.sourceText("Pair a computer", locale: locale)
        }
    }

    public var sfSymbol: String {
        switch self {
        case .account: return "person.crop.circle"
        case .pairedHosts: return "desktopcomputer"
        case .pullRequests: return "arrow.triangle.pull"
        case .mediaStudio: return "photo.on.rectangle"
        case .usage: return "chart.bar.xaxis"
        case .settings: return "gearshape"
        case .pairMachine: return "qrcode.viewfinder"
        }
    }

    public var group: Group {
        switch self {
        case .settings, .pairMachine: return .secondary
        default: return .primary
        }
    }

    /// The RN route each row opens. A row shows only while a native screen draws it.
    public var routeName: GoatRouteName {
        switch self {
        case .account: return .settingsAccount
        case .pairedHosts: return .settingsEnvironments
        case .pullRequests: return .pullRequests
        case .mediaStudio: return .mediaStudio
        case .usage: return .settingsUsage
        case .settings: return .settings
        case .pairMachine: return .settingsEnvironmentNew
        }
    }
}

extension WorkspaceViewModel {
    // MARK: - Account menu (RN AccountMenuPopover)

    /// RN rows whose screen exists. Media Studio also needs a machine (`AccountMenuPopover.tsx:194,314`).
    public var accountMenuItems: [AccountMenuItem] {
        AccountMenuItem.allCases.filter { item in
            guard navigator.canOpen(item.routeName) else { return false }
            return item != .mediaStudio || !(snapshot?.machines ?? []).isEmpty
        }
    }

    /// RN shows `gt("GOAT")` as the account name until GOAT 2 accounts land.
    public var accountMenuTitle: String {
        "GOAT"
    }

    public var accountMenuSubtitle: String {
        localizedAccountMenuSubtitle(locale: GoatL10n.activeLocale)
    }

    public func localizedAccountMenuSubtitle(locale: Locale) -> String {
        let machines = snapshot?.machines ?? []
        guard !machines.isEmpty else {
            return GoatL10n.isKoreanLocale(locale)
                ? GoatL10n.string(.libraryNoPairedMachines, locale: locale)
                : GoatL10n.sourceText("No hosts paired", locale: locale)
        }
        let online = machines.onlineCount
        return machines.count == 1
            ? GoatL10n.sourceText("\(online) of 1 paired host online", locale: locale)
            : GoatL10n.sourceText("\(online) of \(machines.count) paired hosts online", locale: locale)
    }

    /// RN `selectedMediaEnvironment` (`AccountMenuPopover.tsx:155-162`): the machine chosen in the Machines sheet
    /// (`fleetUi.selectedEnvironmentId`, nil after All machines) if it still exists, else the only machine, else
    /// none. The core's active host is not a user choice.
    public var selectedMediaMachine: MachineSummary? {
        let machines = snapshot?.machines ?? []
        if let chosen = fleetUI.selectedEnvironmentId, let machine = machines.first(where: { $0.id == chosen }) {
            return machine
        }
        if machines.count == 1 { return machines[0] }
        return nil
    }

    public func accountMenuBadge(for item: AccountMenuItem) -> String? {
        switch item {
        case .pairedHosts:
            let count = snapshot?.machines.count ?? 0
            return count > 0 ? "\(count)" : nil
        case .pullRequests:
            // RN's root passes no `openPrCount`, so the row has no number outside demo mode
            // (`AccountMenuPopover.tsx:178`, `WorkspaceRootScreen.tsx:563-567`).
            return nil
        case .mediaStudio:
            // The chosen machine's name, only when there is a choice (`AccountMenuPopover.tsx:318-322`).
            guard (snapshot?.machines.count ?? 0) > 1, let machine = selectedMediaMachine else { return nil }
            return machine.name.isEmpty ? nil : machine.name
        case .account, .usage, .settings, .pairMachine:
            return nil
        }
    }

    public func presentAccountMenu() {
        // RN suppresses the popover while Settings is open (`WorkspaceRootScreen.tsx:563-567`).
        guard !navigator.isSettingsOpen else { return }
        isPickingMediaMachine = false
        isAccountMenuPresented = true
    }

    public func dismissAccountMenu() {
        isPickingMediaMachine = false
        isAccountMenuPresented = false
    }

    /// RN `runAction`: closes the popover, then opens the row's destination.
    public func selectAccountMenuItem(_ item: AccountMenuItem) {
        if item == .mediaStudio {
            openMediaStudioFromAccountMenu()
            return
        }
        dismissAccountMenu()
        switch item {
        case .account, .pairedHosts, .usage:
            if let page = GoatRoute.settingsPageRoute(item.routeName) {
                navigator.openSettings(page, returnToOriginTab: true)
            }
        case .pairMachine:
            let intent = (snapshot?.machines.isEmpty ?? true) ? "hub" : "add-server"
            if let page = GoatRoute.settingsPageRoute(item.routeName, GoatRouteParams(["intent": intent])) {
                navigator.openSettings(page, returnToOriginTab: true)
            }
        case .pullRequests:
            navigator.navigate(.pullRequests)
        case .settings:
            // iOS selects the Settings tab in place and keeps the dock (`AccountMenuPopover.tsx:206-212`).
            navigator.selectSettingsTab()
        case .mediaStudio:
            break
        }
    }

    /// Media Studio row: one resolved machine opens Media; several with none chosen swap the card for the
    /// machine list (`AccountMenuPopover.tsx:194-204`).
    private func openMediaStudioFromAccountMenu() {
        if let machine = selectedMediaMachine {
            dismissAccountMenu()
            navigator.navigate(.mediaStudio(environmentId: machine.id))
        } else if !(snapshot?.machines ?? []).isEmpty {
            isPickingMediaMachine = true
        }
    }

    /// A machine picked from the popover's Media Studio list.
    public func selectMediaMachine(id: String) {
        dismissAccountMenu()
        navigator.navigate(.mediaStudio(environmentId: id))
    }

    // MARK: - Dock and new work

    /// The iPad tab bar's items: the four tabs, then Settings once a screen draws RN's `Settings` route (until
    /// then the item would be a dead control, since `selectSettingsTab()` refuses an unregistered route).
    public var padTabSlots: [WorkspaceSlot] {
        WorkspaceTab.allCases.map { .tab($0) } + (navigator.canOpen(.settings) ? [.settings] : [])
    }

    /// The dock's composer pill label, or `nil` when the tab has none (`WorkspaceMuseDock.tsx:146-152`).
    /// Like the account-menu rows, the pill shows only once the screen it opens is registered, so the dock never
    /// offers a control that cannot open (Message GOAT needs `GoatBot`; New thread needs a draft resolver or
    /// `NewTaskProject`).
    public var dockComposerPlaceholder: String? {
        localizedDockComposerPlaceholder(locale: GoatL10n.activeLocale)
    }

    public func localizedDockComposerPlaceholder(locale: Locale) -> String? {
        guard !navigator.isSettingsOpen else { return nil }
        switch selectedTab {
        case .bots:
            return navigator.canOpen(.goatBot)
                ? WorkspaceTab.bots.localizedMuseComposerPlaceholder(locale: locale)
                : nil
        case .threads:
            if usesTerminalComposer {
                return GoatL10n.isKoreanLocale(locale)
                    ? GoatL10n.string(.terminalNewSession, locale: locale)
                    : GoatL10n.sourceText("New terminal", locale: locale)
            }
            return canStartNewTask ? GoatL10n.string(.actionNewThread, locale: locale) : nil
        case .inbox, .library: return nil
        }
    }

    /// Whether New thread can open its resolved screen (RN `handleStartNewTask`, P11N-08).
    public var canStartNewTask: Bool {
        if let route = newTaskDestination?() {
            return navigator.registry.canDraw(route)
        }
        return navigator.canOpen(.newTaskProject)
    }

    /// RN `terminalComposer` (`WorkspaceMuseDock.tsx:149-150`): the Threads tab, its Terminals filter on, and a
    /// terminal launcher.
    private var usesTerminalComposer: Bool {
        selectedTab == .threads && threadsTabFilter.showsTerminals && newTerminalAction != nil
    }

    /// The composer pill (`WorkspaceMuseDock.tsx:154-170`): selection haptic, then Message GOAT opens GoatBot,
    /// New terminal opens the terminal launcher and New thread starts a new task.
    public func dockComposerTapped() {
        guard dockComposerPlaceholder != nil else { return }
        navigator.effects.selectionHaptic()
        if selectedTab == .bots {
            navigator.selectDetail(.goatBot())
        } else if usesTerminalComposer, let newTerminalAction {
            newTerminalAction()
        } else {
            startNewTask()
        }
    }

    /// Message GOAT and New thread take words in the dock. New terminal is only a button.
    var dockTakesText: Bool { !usesTerminalComposer }

    /// Opens the screen the words of the dock are for. It takes them once it is ready.
    func openDockMessage(sends: Bool) {
        let tab = selectedTab
        dockComposerTapped()
        if !navigator.path.isEmpty { WorkspaceDockDraft.shared.hand(tab, sends: sends) }
    }

    /// RN `handleStartNewTask`: a Thread draft becomes the workspace page; Choose project is pushed.
    public func startNewTask() {
        guard canStartNewTask else { return }
        let route = newTaskDestination?() ?? .newTaskProject(defaultMachine: true)
        if route.name == .thread {
            navigator.selectDetail(route)
        } else {
            navigator.navigate(route)
        }
    }

    /// The Threads status pill opens Environments in Settings (`ThreadsTabHeader.tsx:25-32`). `nil` while no
    /// screen draws Environments, which disables the pill like RN's missing `onPress`.
    public var openEnvironmentSettingsAction: (() -> Void)? {
        guard navigator.canOpen(.settingsEnvironments), let page = GoatRoute.settingsPageRoute(.settingsEnvironments) else {
            return nil
        }
        return { [weak self] in self?.navigator.openSettings(page) }
    }

    /// RN draws `wifi.slash` in the status pill for a degraded connection, not while it is still connecting
    /// (`WorkspaceConnectionTitle.tsx:217-224`). RN's "degraded" pill means no working connection; native
    /// `.degraded` is a working one, so it draws nothing (`countsAsOnline`).
    public var connectionIsDegraded: Bool {
        guard let status = snapshot?.activeMachine?.status else { return false }
        return !status.countsAsOnline && status != .connecting
    }
}
