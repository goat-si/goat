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
        LiveSurfaceDestinations.register(into: registry, navigator: workspace.navigator, clients: .current)
        // The one app-wide preference document (RN keeps one settings store); the app root reads its appearance.
        let settingsPreferences = SettingsPreferences.app
        let settingsPages = SettingsPageDestinations.live(SettingsPageContext(
            client: workspace.client,
            preferences: settingsPreferences,
            identity: workspace.identity,
            machines: { [weak workspace] in
                (workspace?.snapshot?.machines ?? []).map { SettingsMachineRecord(hubMachine: SettingsHubMachine(summary: $0)) }
            },
            // RN's Machines pill opens FleetSwitcherSheet (SettingsEnvironmentsRouteScreen.tsx:392-406): a pick opens
            // that machine's Settings detail, Pair opens Add Environment, and the hub is selected. No hub store exists
            // yet, so the hub is the first machine (as on the page) and Set as Hub stays off (no onSetHub).
            fleetSheet: { [weak workspace] after in
                guard let workspace else { return AnyView(EmptyView()) }
                let machines = workspace.snapshot?.machines ?? []
                let hubID = machines.first?.id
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
                    onTogglePin: { fleetUI.togglePin($0) },
                    onPairMachine: { after { openFleetPair(in: navigator) } }
                ))
            },
            hostedByNavigator: true,
            canOpenExternal: { [weak workspace] name in
                guard let workspace, let route = GoatRouteName(rawValue: name.rawValue) else { return false }
                return workspace.navigator.canOpen(route)
            }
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
            guard let routeName = GoatRouteName(rawValue: name.rawValue) else { continue }
            registry.registerPartial(routeName) { route in
                SettingsRouteRequest(route: route).flatMap { settingsPages.page(for: $0, onOpen: openRoute) }
            }
        }
        registerAddEnvironment(into: registry, workspace: workspace)
        registry.registerPartial(.artifactViewer) { [weak workspace] route in
            workspace.flatMap { ArtifactViewerDestination.view(for: route, workspace: $0) }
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
        // Files, Terminal and Project Files (lane s6b, #6561).
        registry.register(.threadFiles) { [weak workspace] route in
            if let workspace, case .threadFiles(let context) = route {
                FilesRouteScreen(context: context, client: workspace.client)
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
                    machineName: workspace.snapshot?.machines.first { $0.id == context.environmentId }?.name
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
                GitOverviewSheetView(thread: ref, client: workspace.client)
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
        NewTaskDestinations.register(into: registry, workspace: workspace)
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

    /// Opens a Settings route through the navigator once its screen is registered (this lane's pages, Decision
    /// inbox, Add Environment); an unregistered route does nothing instead of tripping the navigator's assertion,
    /// and the hub does not draw its row.
    /// Fleet sheet pick on Settings > Paired hosts: the machine's detail (RN openEnvironment).
    static func openFleetPick(_ environmentID: String, in navigator: GoatNavigator) {
        openSettingsRoute(SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": environmentID]), in: navigator)
    }

    /// Fleet sheet Pair machine on Settings > Paired hosts: Add Environment with no params (RN navigate("SettingsEnvironmentNew")).
    static func openFleetPair(in navigator: GoatNavigator) {
        openSettingsRoute(SettingsRouteRequest(.settingsEnvironmentNew), in: navigator)
    }

    static func openSettingsRoute(_ request: SettingsRouteRequest, in navigator: GoatNavigator) {
        guard let route = GoatRoute(settings: request), navigator.canOpen(route.name) else { return }
        navigator.navigate(route)
    }

    // MARK: - Add Environment (RN `SettingsEnvironmentNew`, lane S1b)

    /// RN pushes Add Environment as a card (`Stack.tsx`, no presentation set). Every entry point (Settings rows
    /// with their intent params, the account menu's Pair a machine, the Machines sheet, empty states) opens this
    /// route directly or through `WorkspaceViewModel.presentPairing(route:)`, so one page draws them all.
    static func registerAddEnvironment(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        registry.register(.settingsEnvironmentNew) { [weak workspace] route in
            if let workspace {
                WorkspaceAddEnvironmentPage(
                    workspace: workspace,
                    route: AddEnvironmentRoute(settingsParams: SettingsRouteRequest(route: route)?.params ?? [:])
                )
            }
        }
    }
}

/// The Add Environment card. It reuses the pairing model `presentPairing(route:)` created, or makes one for the
/// route when the navigator opened it directly (account menu, links). Finishing pops the card and refreshes.
private struct WorkspaceAddEnvironmentPage: View {
    let workspace: WorkspaceViewModel
    @State private var model: PairingViewModel

    init(workspace: WorkspaceViewModel, route: AddEnvironmentRoute) {
        self.workspace = workspace
        _model = State(initialValue: workspace.activePairingViewModel
            ?? PairingViewModel(client: workspace.client, identity: workspace.identity, route: route))
    }

    var body: some View {
        let owner = workspace
        let model = model
        return AddEnvironmentView(viewModel: model, presentation: .card)
            .onAppear { [weak owner] in
                model.onFinished = { [weak owner] in
                    guard let workspace = owner else { return }
                    if workspace.navigator.path.last?.name == .settingsEnvironmentNew {
                        workspace.navigator.leaveSettingsPage(fallback: .settingsEnvironments)
                    }
                    workspace.dismissPairing()
                    Task { await workspace.refresh() }
                }
            }
            .onDisappear {
                if workspace.navigator.path.last?.name != .settingsEnvironmentNew,
                   workspace.activePairingViewModel === model {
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
