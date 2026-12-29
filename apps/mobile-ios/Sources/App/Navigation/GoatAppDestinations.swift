import SwiftUI

/// The one place feature lanes register the native screen for an RN route (charter section 4: one line per
/// route is the hook a lane adds outside its own files). Runs after `WorkspaceViewModel`'s own
/// registrations, so a line here replaces them. Example:
///
/// ```swift
/// registry.register(.settingsUsage) { _ in UsageScreenView(client: workspace.client) }
/// registry.register(.gitOverview) { route in
///     if case .gitOverview(let ref) = route { GitOverviewSheet(thread: ref, client: workspace.client) }
/// }
/// ```
///
/// Routes with no line here and no workspace registration are refused by `GoatNavigator` (assertion in
/// Debug), and entry points that RN only shows for working screens stay hidden.
@MainActor
public enum GoatAppDestinations {
    public static func register(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        ComposerDictationEngine.registerClientProvider { [weak workspace] in workspace?.client }
        LiveSurfaceDestinations.register(
            into: registry,
            navigator: workspace.navigator,
            clients: workspace.liveSurfaceClients
        )
        // The one app-wide preference document (RN keeps one settings store); the app root reads its appearance.
        let settingsPreferences = SettingsPreferences.app
        var accountService: (any SettingsAccountServing)? = LiveSettingsAccountService.make(workspace.client)
        #if DEBUG
        if GoatPreviewDemoLaunch.isRequested() { accountService = SettingsAccountPreviewFixtures.demoService() }
        #endif
        let settingsPages = SettingsPageDestinations.live(SettingsPageContext(
            client: workspace.client,
            preferences: settingsPreferences,
            identity: workspace.identity,
            machines: { [weak workspace] in
                (workspace?.snapshot?.machines ?? []).map { SettingsMachineRecord(hubMachine: SettingsHubMachine(summary: $0)) }
            },
            // RN's Machines pill opens FleetSwitcherSheet (SettingsEnvironmentsRouteScreen.tsx:392-406): a pick opens
            // that machine's Settings detail, Pair opens Add Environment, and Set as Hub persists the chosen hub (`P1-27`).
            fleetSheet: { [weak workspace] after in
                guard let workspace else { return AnyView(EmptyView()) }
                let machines = workspace.snapshot?.machines ?? []
                let overrides = SettingsMachineDeviceOverridesStore.shared
                let persistedHub = overrides.selectedHubID
                let hubID = machines.first(where: { $0.id == persistedHub })?.id ?? machines.first?.id
                let navigator = workspace.navigator
                let fleetUI = workspace.fleetUI
                return AnyView(FleetSwitcherSheetView(
                    machines: FleetMachineSummary.fleet(from: machines, threads: workspace.snapshot?.threads ?? []),
                    selectedEnvironmentId: hubID,
                    hubEnvironmentId: hubID,
                    pinnedIds: fleetUI.pinnedIds,
                    recentIds: fleetUI.recentIds,
                    onSelectMachine: { id in
                        guard let id else { return }
                        after { openFleetPick(id, in: navigator) }
                    },
                    onSetHub: { id in
                        overrides.setSelectedHubID(id)
                    },
                    onTogglePin: { fleetUI.togglePin($0) },
                    onPairMachine: { after { openFleetPair(in: navigator) } }
                ))
            },
            hostedByNavigator: true,
            canOpenExternal: { [weak workspace] name in
                guard let workspace, let route = GoatRouteName(rawValue: name.rawValue) else { return false }
                return workspace.navigator.canOpen(route)
            },
            accountService: accountService,
            waitingCount: { [weak workspace] in workspace?.needsYouCount ?? 0 },
            openInbox: { [weak workspace] in workspace?.navigator.selectTab(.inbox) }
        ))
        let openRoute: @MainActor (SettingsRouteRequest) -> Void = { [weak workspace] request in
            if let workspace { openSettingsRoute(request, in: workspace.navigator) }
        }
        registry.register(.settings) { [weak workspace] _ in
            // Drawn only while the Settings tab is open: the shell keeps hidden slots mounted inside its one
            // NavigationStack, so a hidden hub would still put its "Settings" title, toolbar and rows into the
            // shared navigation bar and the accessibility tree on every tab. Closing removes the hub, which resets
            // its scope and checklist review the way settingsClosed() does.
            if let workspace, workspace.navigator.isSettingsOpen {
                SettingsTabRootView(
                    client: workspace.client,
                    preferences: settingsPreferences,
                    identity: workspace.identity,
                    capabilities: SettingsHostCapabilities(account: accountService == nil ? nil : true),
                    destinations: settingsPages,
                    isOpen: workspace.navigator.isSettingsOpen,
                    embedsNavigationStack: false,
                    // A row shows only when the navigator can open its route, this lane's pages and other lanes'
                    // screens alike (Decision inbox appears once the inbox lane registers it).
                    canOpenRoute: { [weak workspace] name in
                        guard let workspace, let route = GoatRouteName(rawValue: name.rawValue) else { return false }
                        return workspace.navigator.canOpen(route)
                    },
                    onRoute: openRoute
                )
            }
        }
        // Every page this lane builds, one registration per RN route; the navigator applies RN's presentation.
        for name in settingsPages.routeNames {
            if name == .settingsMemory && usesLiveMemory(workspace.client) { continue }
            guard let routeName = GoatRouteName(rawValue: name.rawValue) else { continue }
            registry.registerPartial(routeName) { route in
                SettingsRouteRequest(route: route).flatMap { settingsPages.page(for: $0, onOpen: openRoute) }
            }
        }
        registerLiveMemory(into: registry, workspace: workspace)
        registerLiveProviderAccounts(into: registry, workspace: workspace)
        registerLiveProjectOverview(into: registry, workspace: workspace)
        registerAddEnvironment(into: registry, workspace: workspace)
        registry.registerPartial(.artifactViewer) { [weak workspace] route in
            workspace.flatMap { ArtifactViewerDestination.view(for: route, workspace: $0) }
        }
        registry.register(.notes) { [weak workspace] _ in
            if let workspace { NotesRouteScreen(workspace: workspace) }
        }
        registry.register(.note) { [weak workspace] route in
            if let workspace, case .note(let environmentId, let path) = route {
                NoteDetailRouteScreen(environmentID: environmentId, path: path, workspace: workspace)
            }
        }
        registry.register(.noteConflict) { [weak workspace] route in
            if let workspace, case .noteConflict(let params) = route {
                NoteConflictRouteScreen(params: params, workspace: workspace)
            }
        }
        registry.register(.noteStartWork) { [weak workspace] route in
            if let workspace, case .noteStartWork(let params) = route {
                NoteStartWorkRouteScreen(params: params, workspace: workspace)
            }
        }
        registry.register(.threadInspectorFullscreen) { [weak workspace] route in
            if let workspace, case .threadInspectorFullscreen(let ref) = route {
                ThreadInspectorFullscreenView(
                    ref: ref,
                    workspace: workspace,
                    onClose: { workspace.navigator.dismissPresentation() }
                )
            }
        }
        registry.register(.goatBot) { [weak workspace] route in
            if let workspace { GoatBotRouteScreen(route: route, workspace: workspace) }
        }
        registry.register(.settingsDecisionInbox) { [weak workspace] _ in
            if let workspace { DecisionInboxRouteScreen(workspace: workspace) }
        }
        registry.register(.decisions) { [weak workspace] _ in
            if let workspace { DecisionsRouteScreen(workspace: workspace) }
        }
        registry.register(.threadBackgroundWork) { [weak workspace] route in
            if let workspace, case .threadBackgroundWork(let ref) = route {
                ThreadBackgroundWorkRouteScreen(ref: ref, client: workspace.client, navigator: workspace.navigator)
            }
        }
        registry.register(.threadAgents) { [weak workspace] route in
            if let workspace, case .threadAgents(let ref) = route {
                ThreadAgentsRouteScreen(ref: ref, client: workspace.client, navigator: workspace.navigator)
            }
        }
        // Files, Terminal and Project Files (lane s6b, #6561).
        registry.register(.threadFiles) { [weak workspace] route in
            if let workspace, case .threadFiles(let context) = route {
                WorkspaceThreadFilesScreen(context: context, workspace: workspace)
            }
        }
        registry.register(.projectFiles) { [weak workspace] route in
            if let workspace, case .projectFiles(let environmentId, let projectId, let cwd, let projectName) = route {
                FilesRouteScreen(
                    context: GoatFilesContext(environmentId: environmentId, projectId: projectId, cwd: cwd, projectName: projectName),
                    client: workspace.client
                )
            }
        }
        registry.register(.threadFile) { [weak workspace] route in
            if let workspace, case .threadFile(let context, let path, let line) = route {
                FileRouteScreen(
                    context: context, path: path, line: line, client: workspace.client,
                    machineName: workspace.snapshot?.machines.first { $0.id == context.environmentId }?.name,
                    inspector: workspace.fileInspectorControls(for: context)
                )
            }
        }
        registry.register(.threadTerminal) { [weak workspace] route in
            if let workspace, case .threadTerminal(let ref, let target) = route {
                TerminalRouteScreen(ref: ref, target: target, client: workspace.client)
            }
        }
        // Pull Requests (lane s12: all 13 RN pull request routes).
        PullRequestsDestinations.register(into: registry, workspace: workspace)
        // Review and Git sheets (lane s10, TICKET-16 / TICKET-20).
        registry.register(.threadReview) { [weak workspace] route in
            if let workspace, case .threadReview(let ref) = route {
                ThreadReviewScreen(thread: ref, client: workspace.client)
            }
        }
        registry.register(.threadReviewComment) { [weak workspace] route in
            if let workspace, case .threadReviewComment(let ref) = route {
                ThreadReviewCommentSheet(thread: ref, client: workspace.client)
            }
        }
        registry.register(.gitOverview) { [weak workspace] route in
            if let workspace, case .gitOverview(let ref) = route {
                GitOverviewSheetView(
                    thread: ref,
                    client: workspace.client,
                    makeWorktreeInventory: worktreeInventoryFactory(thread: ref, client: workspace.client)
                )
            }
        }
        registry.register(.gitCommit) { [weak workspace] route in
            if let workspace, case .gitCommit(let ref) = route {
                GitCommitSheetView(thread: ref, client: workspace.client)
            }
        }
        registry.register(.gitBranches) { [weak workspace] route in
            if let workspace, case .gitBranches(let ref) = route {
                GitBranchesSheetView(thread: ref, client: workspace.client)
            }
        }
        registry.register(.gitConfirm) { [weak workspace] route in
            if let workspace, case .gitConfirm(let ref, let action) = route {
                GitConfirmSheetView(thread: ref, confirmAction: action, client: workspace.client)
            }
        }
        // Media Studio (lane s13b, Stack.tsx:675-681).
        registry.register(.mediaStudio) { [weak workspace] route in
            if let workspace, case .mediaStudio(let environmentId) = route {
                MediaStudioRouteView(environmentId: environmentId, workspace: workspace)
            }
        }
        // New thread draft and NewTask routes (lane S8c, Stack.tsx:820-891).
        let newTaskFlow = NewTaskDestinations.register(into: registry, workspace: workspace)
        registerProjectsAndQueue(into: registry, workspace: workspace)
        registerIssueDetail(into: registry, workspace: workspace)
        // The iPad files column beside a draft's file reads the draft project's files.
        workspace.draftFilesContext = { [weak newTaskFlow] in
            newTaskFlow.flatMap { NewTaskFilesRouteSupport.filesContext(for: $0) }
        }
        // Thread model & reasoning picker routes (lane s8, P8B1-01, Stack.tsx:977-984).
        registry.register(.threadSettingsSheet) { [weak workspace] route in
            if let workspace, case .threadSettingsSheet(let ref) = route {
                let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
                ComposerPickerRouteView(
                    viewModel: workspace.detailViewModel(for: ref.threadId, machineID: machineID),
                    initialStage: .effort
                )
            }
        }
        registry.register(.threadModelPicker) { [weak workspace] route in
            if let workspace, case .threadModelPicker(let ref) = route {
                let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
                ComposerPickerRouteView(
                    viewModel: workspace.detailViewModel(for: ref.threadId, machineID: machineID),
                    initialStage: .models
                )
            }
        }
    }

    /// The Worktrees sheet's model for a thread, or nil when the client has no worktree calls. The model itself asks
    /// the client which machine the thread runs on before it lists or removes anything.
    static func worktreeInventoryFactory(
        thread: GoatThreadRef, client: any GoatCoreClientProtocol
    ) -> (@MainActor () -> WorktreeInventoryViewModel?)? {
        guard let inventory = client as? any GoatWorktreeInventoryClientProtocol else { return nil }
        let removal = client as? any GoatWorktreeRemovalClientProtocol
        var restore: (@Sendable (String) async throws -> ThreadWorkspaceRestoreResult)?
        if let ops = client as? any GoatThreadOpsControlClientProtocol {
            restore = { threadID in try await ops.restoreThreadWorkspace(threadID: threadID, mode: .restore) }
        }
        let restoreHandler = restore
        return {
            WorktreeInventoryViewModel(
                client: inventory,
                environmentID: thread.environmentId,
                threadID: HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId),
                removalClient: removal,
                restoreHandler: restoreHandler
            )
        }
    }

    /// Opens a Settings route through the navigator once its screen is registered (this lane's pages, Decision
    /// inbox, Add Environment); an unregistered route does nothing instead of tripping the navigator's assertion,
    /// and the hub does not draw its row.
    /// Fleet sheet pick on Settings > Paired hosts: the machine's detail (RN openEnvironment).
    static func openFleetPick(_ environmentID: String, in navigator: GoatNavigator) {
        openSettingsRoute(SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": environmentID]), in: navigator)
    }

    /// Fleet sheet Pair machine on Settings > Paired hosts: Add Environment to add another machine without overwriting existing hosts.
    static func openFleetPair(in navigator: GoatNavigator) {
        openSettingsRoute(SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "add-server"]), in: navigator)
    }

    static func openSettingsRoute(_ request: SettingsRouteRequest, in navigator: GoatNavigator) {
        guard let route = GoatRoute(settings: request), navigator.canOpen(route.name) else { return }
        navigator.navigate(route)
    }

    /// The pairing model for a form. The card reuses the model `presentPairing(route:)` made only for that same
    /// route and only when no link delivered it; a link that refilled the form (RN `pairingFormLinkAction`) or
    /// brought an invite gets a new model, so a link never runs what the card was opened for (a hub change, an added
    /// route) and never brings back the model the card started with. Sheets always start their own.
    static func pairingModel(
        for route: AddEnvironmentRoute, delivered: Bool = false, presentation: AddEnvironmentView.Presentation,
        workspace: WorkspaceViewModel
    ) -> PairingViewModel {
        if presentation == .card, !delivered, route.penDeepLink == nil, let active = workspace.activePairingViewModel,
           AddEnvironmentRoute(settingsParams: active.route.settingsParams) == route {
            active.onMachinesChanged = { [weak workspace] in await workspace?.refresh() }
            if active.accountCard == nil { active.accountCard = PairingAccountCard.model(for: workspace.cloudAccountClient) }
            if active.makeApprovalViewModel == nil {
                active.makeApprovalViewModel = makeApprovalViewModelFactory(workspace: workspace, model: active)
            }
            return active
        }
        let model = PairingViewModel(client: workspace.client, identity: workspace.identity, route: route)
        model.onMachinesChanged = { [weak workspace] in await workspace?.refresh() }
        // RN's account card above the scan card (ConnectionsNewRouteScreen.tsx:900), when the client has account calls.
        model.accountCard = PairingAccountCard.model(for: workspace.cloudAccountClient)
        model.makeApprovalViewModel = makeApprovalViewModelFactory(workspace: workspace, model: model)
        return model
    }

    /// Wires 12C's `QrApprovalSheetView` onto `AddEnvironmentView` (`P0-19`, RN `ConnectionsNewRouteScreen.tsx:993`).
    static func makeApprovalViewModelFactory(
        workspace: WorkspaceViewModel,
        model: PairingViewModel,
        nowMs: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1_000) }
    ) -> @MainActor (String) -> QrApprovalViewModel? {
        { [weak workspace, weak model] raw in
            guard let workspace else { return nil }
            guard let approvalClient = workspace.qrApprovalClient
                ?? (workspace.client as? any GoatQrApprovalProviding)?.makeQrApprovalClient() else {
                return nil
            }
            guard case .approval(let request) = classifyQrApprovalScan(raw, nowMs: nowMs()) else {
                return nil
            }
            let snapshotMachines = workspace.snapshot?.machines ?? []
            let machines = snapshotMachines.isEmpty ? (model?.machines ?? []) : snapshotMachines
            let hosts = machines.map { machine in
                QrApprovalHostOption(
                    id: machine.id,
                    label: machine.name,
                    connected: machine.status == .online || machine.status == .degraded
                )
            }
            return QrApprovalViewModel(
                request: request,
                hosts: hosts,
                client: approvalClient,
                authorizer: workspace.biometricAuthorizer,
                now: nowMs
            )
        }
    }

    // MARK: - Add Environment (RN `SettingsEnvironmentNew`, lane S1b)

    /// RN pushes Add Environment as a card (`Stack.tsx`, no presentation set). Every entry point (Settings rows
    /// with their intent params, the account menu's Pair a machine, the Machines sheet, empty states) opens this
    /// route directly or through `WorkspaceViewModel.presentPairing(route:)`, so one page draws them all.
    static func registerAddEnvironment(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        // Sample data cannot pair: every way to the pairing form ends the demo and opens the real one.
        if (workspace.client as? PreviewGoatCoreClient)?.demoMode != nil {
            for name in [GoatRouteName.settingsEnvironmentNew, .pair, .connectionsNew] {
                registry.register(name) { _ in DemoModePairingGate() }
            }
            return
        }
        registry.register(.settingsEnvironmentNew) { [weak workspace] route in
            if let workspace {
                let params = route.pairingParams?.values ?? [:]
                WorkspaceAddEnvironmentPage(
                    workspace: workspace,
                    route: AddEnvironmentRoute(settingsParams: params),
                    delivered: params["linkDelivery"] != nil
                )
                // A link that refills the card restarts the form with the new params (RN REPLACE_PARAMS).
                .id(route)
            }
        }
        // RN `Pair` and `ConnectionsNew` (`Stack.tsx:1084-1107`): the same form as a sheet over the current screen,
        // opened by `goat2://pair` and `connections/new` links. Done closes the sheet (`GoatNavigator.leavePairing`).
        for name in [GoatRouteName.pair, .connectionsNew] {
            registry.register(name) { [weak workspace] route in
                if let workspace {
                    WorkspaceAddEnvironmentPage(
                        workspace: workspace,
                        route: AddEnvironmentRoute(settingsParams: route.pairingParams?.values ?? [:]),
                        presentation: .formSheet
                    )
                    // A second link keeps the sheet and restarts its form with the new params (RN REPLACE_PARAMS).
                    .id(route)
                }
            }
        }
        // RN `Connections` (`Stack.tsx:1070-1083`): the Environments sheet the `goat2://connections` link opens.
        registry.register(.connections) { [weak workspace] _ in
            if let workspace {
                WorkspaceConnectionsPage(workspace: workspace, model: connectionsModel(workspace: workspace))
            }
        }
    }

    /// Pair a machine as a sheet. With a computer saved on this phone it adds another one and never replaces the first.
    static func openPairingSheet(for workspace: WorkspaceViewModel) {
        let hasMachines = workspace.snapshot?.machines.isEmpty == false
        workspace.navigator.navigate(.connectionsNew(hasMachines ? GoatRouteParams(AddEnvironmentRoute(intent: .addServer).settingsParams) : .none))
    }

    /// The Environments sheet's model, started from the workspace's machines when it has them; + opens Pair a machine
    /// over it (RN `navigate("ConnectionsNew")`).
    static func connectionsModel(workspace: WorkspaceViewModel) -> ConnectionsSheetModel {
        let model = ConnectionsSheetModel(
            client: GoatCoreMachinesClient(client: workspace.client),
            routing: DevicePullRequestRoutingStore(loadedMachines: { [weak workspace] in workspace?.snapshot?.machines }),
            showsRouting: PullRequestRoutingSwitch.showsSection(for: workspace.client),
            editor: LiveConnectionsEnvironmentEditor(client: workspace.client),
            onRemoved: { [weak workspace] in await workspace?.refresh() },
            onAdd: { [weak workspace] in workspace.map(openPairingSheet) }
        )
        if let machines = workspace.snapshot?.machines { model.adopt(machines) }
        return model
    }
}

/// Keeps one model for the sheet's life and follows the workspace's machines (pairing refreshes the workspace).
private struct WorkspaceConnectionsPage: View {
    let workspace: WorkspaceViewModel
    @State private var model: ConnectionsSheetModel

    init(workspace: WorkspaceViewModel, model: ConnectionsSheetModel) {
        self.workspace = workspace
        _model = State(initialValue: model)
    }

    var body: some View {
        ConnectionsSheetView(model: model)
            .onChange(of: workspace.snapshot?.machines) { _, machines in
                if let machines { model.adopt(machines) }
            }
    }
}

/// The pairing form: the Add Environment card, or the Pair a machine sheet. The card reuses the pairing model
/// `presentPairing(route:)` created unless a link brought another invite; otherwise it makes one for the route.
/// Finishing leaves the form the way RN does (`GoatNavigator.leavePairing`) and refreshes.
private struct WorkspaceAddEnvironmentPage: View {
    let workspace: WorkspaceViewModel
    let presentation: AddEnvironmentView.Presentation
    @State private var model: PairingViewModel

    init(
        workspace: WorkspaceViewModel, route: AddEnvironmentRoute, delivered: Bool = false,
        presentation: AddEnvironmentView.Presentation = .card
    ) {
        self.workspace = workspace
        self.presentation = presentation
        _model = State(initialValue: GoatAppDestinations.pairingModel(
            for: route, delivered: delivered, presentation: presentation, workspace: workspace
        ))
    }

    var body: some View {
        let owner = workspace
        let model = model
        return AddEnvironmentView(viewModel: model, presentation: presentation)
            .onAppear { [weak owner] in
                model.onFinished = { [weak owner] in
                    guard let workspace = owner else { return }
                    workspace.navigator.leavePairing()
                    workspace.dismissPairing()
                    Task { await workspace.refresh() }
                }
            }
            .onDisappear {
                // The card left the stack: drop the model `presentPairing` kept, including one a link replaced.
                if presentation == .card, workspace.navigator.path.last?.name != .settingsEnvironmentNew {
                    workspace.dismissPairing()
                }
            }
    }
}

extension AddEnvironmentRoute {
    /// RN route params of `SettingsEnvironmentNew` (`connectionsNewRouteHelpers.ts:15-28`): `intent` is
    /// `hub`, `change-hub` or `add-server`; `routeFor` makes it an added route; `pen` is an OS camera link.
    init(settingsParams params: [String: String]) {
        let intent: ConnectHubIntent? = switch params["intent"] {
        case "hub": .hub
        case "change-hub": .changeHub
        case "add-server": .addServer
        default: nil
        }
        self.init(
            intent: intent,
            routeFor: params["routeFor"],
            replaceEnvironmentId: params["replaceEnvironmentId"],
            penDeepLink: params["pen"]
        )
    }

    /// The same params, for opening the route.
    var settingsParams: [String: String] {
        var params: [String: String] = [:]
        switch intent {
        case .hub: params["intent"] = "hub"
        case .changeHub: params["intent"] = "change-hub"
        case .addServer: params["intent"] = "add-server"
        case .addRoute, nil: break
        }
        params["routeFor"] = routeFor
        params["replaceEnvironmentId"] = replaceEnvironmentId
        params["pen"] = penDeepLink
        return params
    }
}
