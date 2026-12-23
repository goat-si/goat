import SwiftUI

/// RN BotsTabScreen: header, pinned faces, rows, pair card, offline strip, pending, new-bot sheet.
public struct BotsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.workspaceTabActive) private var isTabActive
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel: BotsViewModel
    @State private var routes: BotsTabRoutes
    @State private var sheet: NewBotSheetModel?
    @State private var scheduler = TaskBotsRecoveryScheduler()
    @State private var tabMounted = false
    @State private var searchText = ""
    @State private var isSearchOpen = false
    @State private var showsConnectApps = false
    @State private var connectApps: SettingsBotConnectorsModel
    @State private var connectAppsClock = BotsConnectAppsClock()

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
        _viewModel = State(initialValue: BotsViewModel())
        let routes = BotsTabRoutes.attached(to: workspace)
        _routes = State(initialValue: routes)
        _connectApps = State(initialValue: BotsConnectApps.model(for: workspace, routes: routes))
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var onlineMachineIDs: [String] {
        (workspace.snapshot?.machines ?? []).filter { $0.status == .online }.map(\.id).sorted()
    }

    private func sendKeptBotMessages() {
        let online = onlineMachineIDs
        guard workspace.client is any GoatBotClientCalls, !(workspace.client is PreviewGoatCoreClient) else { return }
        GoatBotOutbox.shared.attach(workspace.client)
        GoatBotLiveVoiceMachineWatch.shared.follow(client: workspace.client)
        GoatBotOutbox.shared.pumpAll(environmentIDs: online, service: ClientGoatBotFullService(client: workspace.client))
    }

    public var body: some View {
        VStack(spacing: 0) {
            header
            if searchable, isSearchOpen {
                WorkspaceSearchField(BotL10n.searchBots(effectiveLocale), text: $searchText, autoFocus: true, onClear: closeSearch)
            }
            ScrollView {
                content
                    .padding(.bottom, 24)
            }
            .scrollIndicators(.hidden)
            .scrollDismissesKeyboard(.immediately)
        }
        .background(palette.screen.color)
        .environment(\.botFacesComeFromComputers, !(workspace.client is PreviewGoatCoreClient))
        .onAppear {
            tabMounted = true
            syncComputer()
            if let liveBots = workspace.snapshot?.bots, !liveBots.isEmpty {
                viewModel.recordLiveRosterAsync(liveBots)
            }
            armRecovery()
        }
        .onDisappear {
            tabMounted = false
            scheduler.cancel()
        }
        .onChange(of: workspace.snapshot?.bots) { _, liveBots in
            if let liveBots, !liveBots.isEmpty {
                viewModel.recordLiveRosterAsync(liveBots)
                sendKeptBotMessages()
            }
        }
        // Bot messages kept on this phone go out when their computer is back, also while no chat is open.
        .onChange(of: onlineMachineIDs, initial: true) { _, _ in sendKeptBotMessages() }
        .onChange(of: workspace.snapshot?.machines.map(\.id)) { _, _ in sendKeptBotMessages() }
        .task(id: offlinePreloadTaskID) {
            let liveBots = workspace.snapshot?.bots ?? []
            guard liveBots.isEmpty else { return }
            let machines = workspace.snapshot?.machines ?? []
            guard !machines.isEmpty else { return }
            await viewModel.preloadOfflineBotsIfNeeded(for: machines)
        }
        .onChange(of: workspace.snapshot?.activeMachine?.id) { _, machineID in
            viewModel.computerID = machineID ?? ""
            if let sheet, !sheet.isHubTarget, !sheet.openedOnMachineID.isEmpty, sheet.openedOnMachineID != viewModel.computerID {
                self.sheet = nil
            }
            armRecovery()
        }
        .onChange(of: workspace.fleetUI.selectedEnvironmentId) { _, selectedMachineID in
            viewModel.computerID = selectedMachineID ?? workspace.snapshot?.activeMachine?.id ?? ""
        }
        .onChange(of: recoveryOffer) { _, _ in
            armRecovery()
        }
        .onChange(of: searchable) { _, isSearchable in
            if !isSearchable { closeSearch() }
        }
        .task(id: connectAppsReadID) { await readConnectApps() }
        .connectAppsSheet(isPresented: $showsConnectApps, model: connectApps, onClosed: { connectAppsClock.markRead(connectAppsReadID) }) {
            routes.openSettingsPage($0)
        }
        .sheet(item: $sheet) { model in
            NewBotSheet(model: model, onCancel: { sheet = nil }) {
                Task { await submit(model) }
            }
            .environment(\.goatPalette, palette)
        }
        .alert(
            newBotAlert?.title ?? GoatL10n.string(.botsNew, locale: effectiveLocale),
            isPresented: Binding(
                get: { newBotAlert != nil },
                set: { if !$0 { newBotAlert = nil } }
            )
        ) {
            Button(BotL10n.ok(effectiveLocale), role: .cancel) {}
        } message: {
            Text(newBotAlert?.message ?? "")
        }
    }

    private var header: some View {
        let machines = workspace.snapshot?.machines ?? []
        return WorkspaceTabHeader(
            accountInitials: workspace.accountInitials,
            trailingSymbol: "plus",
            trailingAccessibilityLabel: GoatL10n.string(.botsNew, locale: effectiveLocale),
            // P5A2-03: with no machine the plus leads only to Add Environment; hidden until that route is registered.
            trailingVisible: BotsNewBotGate.plusVisible(newBotContext, addEnvironmentAvailable: routes.addEnvironmentAvailable()),
            extraActions: headerActions,
            centerAlignment: .leading,
            onAccountTap: { workspace.presentAccountMenu() },
            onTrailingTap: openNewBot
        ) {
            // With no machine the pill leads only to Add Environment (BotsTabScreen.tsx:768-771): it is hidden until
            // that screen is registered, and the empty centre keeps the account and New bot buttons at the edges.
            if machines.isEmpty && !routes.addEnvironmentAvailable() {
                Spacer(minLength: 0)
            } else {
            WorkspaceMachinePill(
                machine: nil,
                machines: machines,
                selectedMachineName: MachinePillSelection.name(selectedID: workspace.fleetUI.selectedEnvironmentId, machines: machines),
                selectedMachineID: workspace.fleetUI.selectedEnvironmentId,
                needsYouCount: workspace.needsYouCount,
                isActive: workspace.fleetUI.selectedEnvironmentId != nil,
                style: .compact
            ) {
                if machines.isEmpty {
                    routes.openAddEnvironment()
                } else {
                    routes.openMachines()
                }
            }
            }
        }
    }

    private var hasMachines: Bool { !(workspace.snapshot?.machines ?? []).isEmpty }

    /// Search shows over a roster only, and Connect Apps once a computer is paired: neither is ever a dead button.
    private var headerActions: [WorkspaceTabHeaderAction] {
        var actions: [WorkspaceTabHeaderAction] = []
        if searchable {
            actions.append(WorkspaceTabHeaderAction(
                id: "search", glyph: .symbol(isSearchOpen ? "xmark" : "magnifyingglass"),
                accessibilityLabel: isSearchOpen ? GoatL10n.string(.actionCancel, locale: effectiveLocale) : BotL10n.searchBots(effectiveLocale),
                action: toggleSearch
            ))
        }
        if hasMachines {
            let showsDot = connectApps.connectApps.showsReauthDot
            actions.append(WorkspaceTabHeaderAction(
                id: "connect-apps", glyph: .plug, accessibilityLabel: ConnectAppsText.title.string(effectiveLocale),
                accessibilityValue: showsDot ? ConnectAppsText.needsSignInHint.string(effectiveLocale) : "", showsDot: showsDot,
                action: { showsConnectApps = true }
            ))
        }
        return actions
    }

    private func toggleSearch() {
        if isSearchOpen { closeSearch() } else { withAnimation(.snappy(duration: 0.2)) { isSearchOpen = true } }
    }

    /// The dot is about the computer Connect Apps would open: the picked one, else the first connected one.
    private var connectAppsReadID: String {
        guard isTabActive, hasMachines else { return "" }
        return (workspace.fleetUI.selectedEnvironmentId ?? "") + "|" + onlineMachineIDs.joined(separator: ",")
    }

    private func readConnectApps() async {
        guard !connectAppsReadID.isEmpty, !showsConnectApps, connectAppsClock.isDue(connectAppsReadID) else { return }
        connectAppsClock.markRead(connectAppsReadID)
        await connectApps.show(computerID: workspace.fleetUI.selectedEnvironmentId)
    }

    @ViewBuilder
    private var content: some View {
        switch bodyState {
        case .pending(let pending):
            BotsPendingSkeleton(
                bodyState: pending,
                showRecovery: viewModel.recoveryVisible,
                isRetrying: viewModel.isRetryingSync,
                onRecover: recoveryAction(pending.recovery)
            )
        case .pairCard:
            BotsPairCard(onScan: routes.addEnvironmentAvailable() ? { routes.openAddEnvironment() } : nil)
        case .roster(let strip):
            let machines = workspace.snapshot?.machines ?? []
            let effectiveBots = resolvedEffectiveBots(machines: machines)
            if !effectiveBots.isEmpty {
                let machineNamesByID = Dictionary(
                    machines.map { ($0.id, $0.name) },
                    uniquingKeysWith: { first, _ in first }
                )
                let query = searchable && isSearchOpen ? searchText : ""
                let projection = viewModel.rosterProjection(for: effectiveBots)
                    .matching(query, machineNamesByID: machineNamesByID, locale: effectiveLocale)
                if projection.sections.isEmpty {
                    Text(BotL10n.noResults(effectiveLocale))
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 36)
                }
                let avatarLoader = makeAvatarLoader()
                // RN ticks working time once a minute only while visible and a bot is actively working.
                TimelineView(ConditionalMinuteTimelineSchedule(isActive: isTabActive && projection.hasWorkingBot)) { context in
                    BotsRosterColumn(
                        botsByID: projection.botsByID,
                        sections: projection.sections,
                        onlyBot: effectiveBots.count == 1,
                        showAll: viewModel.showAllUnpinned,
                        now: context.date,
                        machines: machines,
                        showMachineName: workspace.fleetUI.selectedEnvironmentId == nil,
                        precomputedMachineNamesByID: machineNamesByID,
                        loadAvatar: avatarLoader,
                        onOpen: { open($0, in: effectiveBots) },
                        onPin: { viewModel.pin(botID: $0.id, in: effectiveBots) },
                        onUnpin: { viewModel.unpin(botID: $0.id, in: effectiveBots) },
                        onToggleMore: { viewModel.toggleShowAll() },
                        hiddenOpen: viewModel.hiddenOpen || BotsRosterProjection.isSearch(query),
                        // A search already shows them, so the tap must not change what comes back after it.
                        onToggleHidden: { if !BotsRosterProjection.isSearch(query) { viewModel.toggleHiddenBots() } },
                        onHide: { viewModel.hide(botID: $0.id, in: effectiveBots) },
                        onUnhide: { viewModel.unhide(botID: $0.id) }
                    )
                }
                if !BotsRosterProjection.isSearch(query) {
                    ConnectAppsEntryRow(showsDot: connectApps.connectApps.showsReauthDot) { showsConnectApps = true }
                        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                        .padding(.top, 16)
                }
            } else if strip == nil {
                VStack(spacing: 12) {
                    Text(BotL10n.noBotsYet(effectiveLocale))
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Button(GoatL10n.string(.actionRefresh, locale: effectiveLocale)) {
                        Task { await workspace.refresh() }
                    }
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: 44)
                    .background(palette.groupedCard.color, in: Capsule())
                    .buttonStyle(.plain)
                }
                .frame(maxWidth: .infinity)
                .padding(.top, 36)
                .padding(.horizontal, 20)
            }
            if let strip {
                BotsConnectionCard(
                    strip: strip,
                    isRetrying: viewModel.isRetryingSync,
                    onRecover: recoveryAction(strip.recovery)
                )
            }
        }
    }

    /// Closing the search shows the whole roster again, as on the Threads tab.
    private func closeSearch() {
        withAnimation(.snappy(duration: 0.2)) {
            isSearchOpen = false
            searchText = ""
        }
    }

    /// One bot needs no search. The button shows only over a roster (web BotSidebar.tsx).
    private var searchable: Bool {
        guard case .roster = bodyState else { return false }
        return resolvedEffectiveBots(machines: workspace.snapshot?.machines ?? []).count > 1
    }

    private func makeAvatarLoader() -> BotAvatarImageLoader {
        let client = workspace.client
        return { env, path in
            if let botCalls = client as? any GoatBotClientCalls {
                return try await botCalls.goatBotLoadAvatar(environmentID: env, path: path)
            }
            return try await client.loadSettingsBotAvatar(environmentID: env, path: path)
        }
    }

    private var offlinePreloadTaskID: String {
        let machineIDs = (workspace.snapshot?.machines ?? []).map(\.id).joined(separator: ",")
        let hasLive = !(workspace.snapshot?.bots ?? []).isEmpty
        return "\(viewModel.computerID)|\(hasLive)|\(machineIDs)"
    }

    private func resolvedEffectiveBots(machines: [MachineSummary]) -> [BotRosterItem] {
        let liveBots = workspace.snapshot?.bots ?? []
        let candidates: [BotRosterItem]
        if liveBots.isEmpty {
            let pairedIDs = Set(machines.map(\.id))
            candidates = viewModel.preloadedOfflineBots.filter { pairedIDs.contains($0.machineID) }.withReach(of: machines)
        } else {
            candidates = liveBots
        }
        return BotsRosterScope.filtered(candidates, selectedMachineID: workspace.fleetUI.selectedEnvironmentId)
    }

    var bodyState: BotsBodyState {
        let snapshot = workspace.snapshot
        let machines = snapshot?.machines ?? []
        let online = machines.onlineCount
        let active = snapshot?.activeMachine
        let effectiveBots = resolvedEffectiveBots(machines: machines)
        let phase: BotsBodyInput.Phase
        let hasSnapshot: Bool
        switch workspace.loadState {
        case .idle:
            phase = .idle
            hasSnapshot = false
        case .loading:
            phase = .loading
            hasSnapshot = snapshot != nil
        case .loaded:
            phase = .loaded
            hasSnapshot = true
        case .failed(let message):
            phase = .failed(message)
            hasSnapshot = snapshot != nil
        }
        return BotsBodyState.resolve(
            BotsBodyInput(
                phase: phase,
                hasSnapshot: hasSnapshot,
                machineCount: machines.count,
                onlineCount: online,
                activeMachineName: active?.name,
                activeMachineOnline: active?.status.countsAsOnline == true,
                retryPossible: true,
                botsCount: effectiveBots.count,
                isBotsSyncing: snapshot?.isBotsSyncing ?? false
            )
        )
    }

    private var recoveryOffer: BotsRecoveryControl? {
        if case .pending(let pending) = bodyState { return pending.recovery }
        return nil
    }

    private func armRecovery() {
        viewModel.armRecovery(delaySeconds: recoveryOffer?.delaySeconds, using: scheduler)
    }

    private func syncComputer() {
        viewModel.computerID = workspace.fleetUI.selectedEnvironmentId ?? workspace.snapshot?.activeMachine?.id ?? ""
    }

    private var newBotContext: BotsNewBotContext {
        let machines = workspace.snapshot?.machines ?? []
        let active = workspace.snapshot?.activeMachine
        let loadingCatalog: Bool
        switch workspace.loadState {
        case .idle, .loading:
            loadingCatalog = workspace.snapshot == nil && machines.isEmpty
        default:
            loadingCatalog = false
        }
        let syncing: Bool
        if case .pending = bodyState { syncing = true } else { syncing = false }
        return BotsNewBotContext(
            loadingCatalog: loadingCatalog,
            hasMachine: !machines.isEmpty,
            syncing: syncing,
            activeMachineID: active?.id,
            activeMachineName: active?.name,
            activeMachineOnline: active?.status.countsAsOnline == true
        )
    }

    private func openNewBot() {
        let machines = workspace.snapshot?.machines ?? []
        let active = workspace.snapshot?.activeMachine
        let takenNames = (workspace.snapshot?.bots ?? []).map(\.name)
        let look = BotLookService(client: workspace.client)
        let hubSnapshot: BotHubTargetSnapshot? = (workspace.client as? any GoatBotClientCalls)?
            .goatBotCreationHubTarget(machines: machines, primaryMachineID: active?.id)

        // #6860 / #6827: in an Auto-Hub fleet, target the directly paired Fleet Hub (or surface its
        // waiting/offline/unpaired notice in NewBotSheet) instead of targeting a non-Hub secondary.
        if let hubSnapshot, hubSnapshot.target != .standalone {
            if !newBotContext.loadingCatalog, newBotContext.hasMachine, !newBotContext.syncing {
                switch hubSnapshot.target {
                case .direct(let envID, let name, _):
                    sheet = NewBotSheetModel(
                        openedOnMachineID: envID,
                        machineName: name,
                        onlineMachines: hubSnapshot.allowedMachines,
                        takenNames: takenNames,
                        canCreate: routes.createBot != nil,
                        hubTarget: hubSnapshot.target,
                        look: look
                    )
                    return
                case .waiting:
                    sheet = NewBotSheetModel(
                        openedOnMachineID: "",
                        machineName: "",
                        onlineMachines: hubSnapshot.allowedMachines,
                        takenNames: takenNames,
                        canCreate: routes.createBot != nil,
                        hubTarget: .waiting,
                        look: look
                    )
                    return
                case .offline(let name), .unpaired(let name):
                    sheet = NewBotSheetModel(
                        openedOnMachineID: "",
                        machineName: name,
                        onlineMachines: hubSnapshot.allowedMachines,
                        takenNames: takenNames,
                        canCreate: routes.createBot != nil,
                        hubTarget: hubSnapshot.target,
                        look: look
                    )
                    return
                case .standalone:
                    break
                }
            }
        }

        switch BotsNewBotGate.evaluate(newBotContext) {
        case .ignore:
            break
        case .openAddEnvironment:
            routes.openAddEnvironment()
        case .alert(let title, let message):
            newBotAlert = NewBotAlert(title: title, message: message)
        case .present(let machineID):
            let online = hubSnapshot?.allowedMachines ?? machines.filter { $0.status.countsAsOnline }.map {
                NewBotSheetModel.MachineChoice(id: $0.id, name: $0.name)
            }
            sheet = NewBotSheetModel(
                openedOnMachineID: machineID,
                machineName: active?.name ?? machineID,
                onlineMachines: online,
                takenNames: takenNames,
                canCreate: routes.createBot != nil,
                hubTarget: .standalone,
                look: look
            )
        }
    }

    @State private var newBotAlert: NewBotAlert?

    private func open(_ entry: BotRosterEntry, in bots: [BotRosterItem]) {
        // RN selects GoatBot for every bot: no member id for the main bot, and a member with no session thread names
        // the roster's machine (BotsTabScreen.tsx:495-510).
        guard let item = bots.first(where: { entry.matches($0) }) else { return }
        routes.openGoatBotRoute(BotsOpenRouting.goatBotRoute(kind: entry.kind, bot: item))
        // The chat covers the list on a phone. On iPad the list stays beside it, and so does the search.
        if isSearchOpen, horizontalSizeClass != .regular { closeSearch() }
    }

    /// Executes a Bots tab recovery control. `.retry` (`Try again`) ALWAYS refreshes in place on the
    /// Bots tab and never pushes a screen onto the navigation stack.
    @MainActor
    static func performRecovery(
        _ recovery: BotsRecoveryControl?,
        viewModel: BotsViewModel,
        routes: BotsTabRoutes,
        machines: () -> [MachineSummary]
    ) async {
        guard let recovery else { return }
        switch recovery.kind {
        case .retry:
            await viewModel.retrySync(using: routes.refresh, machines: machines)
        case .manageMachines:
            routes.openMachinesSettings?()
        }
    }

    private func recover(_ recovery: BotsRecoveryControl?) {
        guard let recovery else { return }
        Task {
            await Self.performRecovery(
                recovery,
                viewModel: viewModel,
                routes: routes,
                machines: { workspace.machines }
            )
        }
    }

    /// The action for a recovery control, or nil to hide it: Manage machines needs a registered Machines page.
    private func recoveryAction(_ recovery: BotsRecoveryControl?) -> (() -> Void)? {
        guard let recovery else { return nil }
        if recovery.kind == .manageMachines, !routes.machinesSettingsAvailable() { return nil }
        return { recover(recovery) }
    }

    private func submit(_ model: NewBotSheetModel) async {
        let openedOn = model.openedOnMachineID
        let tapped = BotsScreenLocation(workspace.navigator)
        guard let create = routes.createBot,
              let outcome = await model.submit(using: create) else { return }
        guard case .success(let result) = outcome else { return }
        // A sheet closes only itself: a late answer for an older sheet leaves a newer one open
        // (BotsTabScreen.tsx:976-977).
        if sheet === model { sheet = nil }
        // P2-1: when opened on a Hub target or from a blocked Hub state where the user chose an
        // allowed standalone machine (`openedOn.isEmpty`), align routing IDs with `result.machineID`.
        let effectiveOpenedOn = openedOn.isEmpty ? result.machineID : openedOn
        let effectiveActiveID = (model.isHubTarget || openedOn.isEmpty)
            ? result.machineID
            : workspace.snapshot?.activeMachine?.id
        switch NewBotCreateRouting.open(
            tabMounted: tabMounted && BotsScreenLocation(workspace.navigator) == tapped,
            activeMachineID: effectiveActiveID,
            openedOnMachineID: effectiveOpenedOn,
            resultMachineID: result.machineID,
            botID: result.botID,
            sessionThreadID: result.sessionThreadID
        ) {
        case .goatBot(let botID):
            routes.openGoatBot(botID)
        case .thread(let threadID, let machineID):
            routes.openThread(threadID, machineID)
        case .none:
            break
        }
    }
}

private struct ConditionalMinuteTimelineSchedule: TimelineSchedule {
    let isActive: Bool

    func entries(from startDate: Date, mode: TimelineScheduleMode) -> AnySequence<Date> {
        guard isActive else {
            return AnySequence(CollectionOfOne(startDate))
        }
        return AnySequence(EveryMinuteTimelineSchedule.everyMinute.entries(from: startDate, mode: mode))
    }
}

private struct NewBotAlert: Identifiable {
    let id = UUID()
    let title: String
    let message: String
}
