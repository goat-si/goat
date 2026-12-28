import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Route-local state of the GoatBot screen: RN keeps the bot Home sheet open state on GoatBotScreen
/// (`homeOpen`, GoatBotScreen.tsx:300,344-351).
@Observable
@MainActor
final class GoatBotRouteState {
    enum PendingDismissAction: Equatable {
        case pushOverChat(GoatRoute)
        case openThread(String)
        case issue(GoatBotIssueDestination)
    }

    var isHomePresented = false
    /// The issue a link in the chat opened.
    var issue: GoatBotIssueDestination?
    /// Action requested from inside the Bot Home sheet, executed ONLY after the sheet cleanly finishes
    /// dismissing so SwiftUI/UIKit never hits a sheet-dismissal-vs-NavigationStack-push touch freeze.
    var pendingActionOnDismiss: PendingDismissAction?

    /// Back-compat accessor for callers inspecting scheduled tasks / settings queued over chat.
    var settingsOnDismiss: GoatRoute? {
        get {
            if case .pushOverChat(let route) = pendingActionOnDismiss { return route }
            return nil
        }
        set {
            pendingActionOnDismiss = newValue.map { .pushOverChat($0) }
        }
    }

    /// Closes Home and queues a Settings page to push over the chat once the sheet has gone.
    func openSettingsOverChat(_ page: GoatRoute) {
        pendingActionOnDismiss = .pushOverChat(page)
        isHomePresented = false
    }

    /// Closes Home and queues opening a thread above `.goatBot` once the sheet has gone.
    func openThreadAfterDismiss(_ threadID: String) {
        pendingActionOnDismiss = .openThread(threadID)
        isHomePresented = false
    }

    /// An issue covers the chat, so Home goes first.
    func open(_ issue: GoatBotIssueDestination) {
        guard isHomePresented else { return self.issue = issue }
        pendingActionOnDismiss = .issue(issue)
        isHomePresented = false
    }

    /// RN sheetGone: executes any queued Home sheet action once the sheet has cleanly dismissed.
    func homeDismissed(navigator: GoatNavigator?, workspace: WorkspaceViewModel? = nil) {
        guard let action = pendingActionOnDismiss else { return }
        pendingActionOnDismiss = nil
        switch action {
        case .pushOverChat(let page):
            navigator?.navigate(page)
        case .openThread(let threadID):
            workspace?.openThread(id: threadID)
        case .issue(let destination):
            issue = destination
        }
    }
}

/// Builds the route's models once, when the screen first draws. SwiftUI re-creates the screen value on every redraw of
/// its parent, and seeding a model reads and sorts every thread of the fleet.
@MainActor
final class GoatBotRouteModels {
    let state = GoatBotRouteState()
    private let make: @MainActor (GoatBotRouteState) -> GoatBotFullViewModel
    private(set) lazy var viewModel: GoatBotFullViewModel = make(state)
    /// The thread and machine lists last handed to the model.
    private var syncedThreads: [ThreadSummary]?
    private var syncedMachines: [MachineSummary]?
    private var syncedHomeWork = false

    init(make: @escaping @MainActor (GoatBotRouteState) -> GoatBotFullViewModel) {
        self.make = make
    }

    /// Hands the workspace's lists to the model when they changed since the last time.
    func sync(from snapshot: WorkspaceSnapshot?, force: Bool = false) {
        let includesHomeWork = state.isHomePresented
        guard force || includesHomeWork != syncedHomeWork
            || !ThreadsViewModel.sameOptionalThreads(syncedThreads, snapshot?.threads)
            || syncedMachines != snapshot?.machines else { return }
        syncedThreads = snapshot?.threads
        syncedMachines = snapshot?.machines
        syncedHomeWork = includesHomeWork
        viewModel.triggerSources = GoatBotRouteScreen.triggerSources(snapshot)
        viewModel.syncWorkspaceContext(from: snapshot, includesHomeWork: includesHomeWork)
    }
}

/// The `GoatBot` route (RN `Stack.tsx` GoatBot, pushed from BotsTabScreen.tsx:495-510): GoatBotChatView on the
/// workspace's data source. The preview client gets the preview bot service; any other client gets the shipping
/// service. A member bot id opens that bot once the roster has loaded; no id opens the main bot (the first listed).
public struct GoatBotRouteScreen: View {
    @State private var models: GoatBotRouteModels
    @State private var isOnScreen = false
    private let attached: Bool
    private let workspace: WorkspaceViewModel

    private var viewModel: GoatBotFullViewModel { models.viewModel }
    private var state: GoatBotRouteState { models.state }

    public init(route: GoatRoute, workspace: WorkspaceViewModel) {
        attached = Self.isAttached(workspace.client)
        self.workspace = workspace
        _models = State(initialValue: GoatBotRouteModels { state in
            Self.makeViewModel(route: route, workspace: workspace, state: state)
        })
    }

    static func makeViewModel(
        route: GoatRoute,
        workspace: WorkspaceViewModel,
        state: GoatBotRouteState
    ) -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(
            service: Self.service(for: workspace.client),
            navigation: Self.navigation(workspace: workspace, state: state, openURL: Self.openExternal)
        )
        GoatBotOutbox.shared.attach(workspace.client)
        GoatBotLiveVoiceMachineWatch.shared.follow(client: workspace.client)
        // The shared outbox can write to the real database. A demo's messages live as long as its screen.
        model.outbox = workspace.isDemoMode ? GoatBotOutbox() : .shared
        Self.request(route, on: model)
        model.navigation = Self.navigation(
            workspace: workspace,
            state: state,
            botMachineID: { [weak model] in model?.bot?.machineID ?? model?.requestedMachineID },
            openURL: Self.openExternal
        )
        model.deferHomeLoad = true
        model.draftStore = .live
        model.unsentFiles = .shared
        model.seed(from: workspace.snapshot)
        model.loadAvatar = { [client = workspace.client] env, path in
            if let botCalls = client as? any GoatBotClientCalls {
                return try await botCalls.goatBotLoadAvatar(environmentID: env, path: path)
            }
            return try await client.loadSettingsBotAvatar(environmentID: env, path: path)
        }
        model.onRetryWorkspaceRefresh = { [weak workspace] in
            await workspace?.refresh()
        }
        model.liveVoiceClient = workspace.client as? any GoatCoreLiveVoiceProviding
        model.isDemo = workspace.isDemoMode
        return model
    }

    /// The bot the route names (RN `botId`) and, P7T1a-13 and P8A2-04, the machine the roster named for it by id
    /// (RN `rosterEnvironmentId`).
    static func request(_ route: GoatRoute, on model: GoatBotFullViewModel) {
        guard case .goatBot(let botId, let rosterEnvironmentId) = route else { return }
        model.requestedBotID = botId
        model.requestedMachineID = rosterEnvironmentId
    }

    /// What the composer's @ can mention: the workspace's machines and its live threads newest first, each thread's
    /// machine named by id (RN useGoatBotTriggerSources.ts:65-103). Archived threads are left out. RN also drops
    /// deleted and subagent threads; ThreadSummary carries neither flag yet.
    static func triggerSources(_ snapshot: WorkspaceSnapshot?) -> GoatBotTriggerSources? {
        guard let snapshot else { return nil }
        let names = Dictionary(snapshot.machines.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        return GoatBotTriggerSources(
            machines: snapshot.machines.map { GoatBotTriggerMachine(id: $0.id, label: $0.name) },
            threads: newestFirst(snapshot.threads.filter { !$0.isArchived }).map { thread in
                GoatBotTriggerThread(
                    id: thread.id,
                    title: BotL10n.threadTitle(thread.title, GoatL10n.activeLocale),
                    machine: names[thread.machineID] ?? thread.machineID,
                    machineID: thread.machineID
                )
            }
        )
    }

    /// RN sorts the @ threads by `updatedAt`, newest first, an unknown time last (useGoatBotTriggerSources.ts:93-102);
    /// equal times keep the workspace's order.
    private static func newestFirst(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        threads.enumerated().sorted { left, right in
            let leftAt = left.element.updatedAt ?? .distantPast
            let rightAt = right.element.updatedAt ?? .distantPast
            return leftAt != rightAt ? leftAt > rightAt : left.offset < right.offset
        }.map(\.element)
    }

    static func service(for client: any GoatCoreClientProtocol) -> any GoatBotFullServicing {
        client is PreviewGoatCoreClient ? PreviewGoatBotFullService(workspaceClient: client) : ClientGoatBotFullService(client: client)
    }

    /// Whether the client can serve GOAT Bot at all: the preview client, or one that provides the bot calls.
    static func isAttached(_ client: any GoatCoreClientProtocol) -> Bool {
        client is PreviewGoatCoreClient || client is any GoatBotClientCalls
    }

    /// What the chat's controls open. Home shows the bot Home sheet, Open thread selects the thread the way RN's
    /// `onSelectThread` does (GoatBotScreen.tsx:1286), Open PR hands the link to the system, an artifact opens the
    /// artifact viewer on its machine (GoatBotNativeFeed.tsx:690-698), and Channels shows and opens its Settings page
    /// only once that page is registered.
    static func navigation(
        workspace: WorkspaceViewModel,
        state: GoatBotRouteState,
        botMachineID: (@MainActor () -> String?)? = nil,
        openURL: @escaping @MainActor (URL) -> Void
    ) -> GoatBotFullNavigation {
        let resolvedMemoryEnvID: @MainActor () -> String? = { [weak workspace] in
            if let botEnv = botMachineID?()?.trimmingCharacters(in: .whitespacesAndNewlines), !botEnv.isEmpty {
                return botEnv
            }
            return workspace?.snapshot?.activeMachine?.id
        }
        var navigation = GoatBotFullNavigation(
            openArtifact: { [weak workspace] artifact in
                // RN opens nothing without the chat's machine (environmentId === null).
                guard let workspace, workspace.navigator.canOpen(.artifactViewer),
                      let machine = GoatBotRouteScreen.artifactMachine(artifact, machines: workspace.snapshot?.machines ?? []) else { return }
                workspace.navigator.navigate(ArtifactViewerDestination.route(for: ArtifactViewerRoute(
                    machineID: machine.id,
                    machineLabel: GoatBotRouteScreen.artifactMachineLabel(artifact, machine: machine),
                    artifactID: artifact.artifactID,
                    version: artifact.version
                )))
            },
            openThread: { [weak workspace, weak state] threadID in
                let machineID = GoatBotThreadLinks.machineID(
                    for: threadID, botMachineID: botMachineID?(), threads: workspace?.snapshot?.threads ?? []
                )
                if let state, state.isHomePresented {
                    state.openThreadAfterDismiss(machineID.map { HostScopedThreadID.format(environmentID: $0, threadID: threadID) } ?? threadID)
                } else {
                    dismissKeyboard()
                    workspace?.openThread(id: threadID, machineID: machineID)
                }
            },
            openURL: openURL,
            // RN puts the keyboard away before Home opens, so the sheet never opens over it (GoatBotScreen.tsx:344-351).
            openHome: { [weak workspace, weak state] in
                dismissKeyboard()
                // The Bots tab may not have been shown yet, for example after a notification opened the chat.
                if let workspace { workspace.botsTabModel.computerID = BotsViewModel.shownComputerID(in: workspace) }
                state?.isHomePresented = true
            },
            openChannels: { [weak workspace, weak state] in
                guard let navigator = workspace?.navigator, navigator.canOpen(.settingsChannels),
                      let route = GoatRoute.settingsPageRoute(.settingsChannels) else { return }
                if let state, state.isHomePresented {
                    state.openSettingsOverChat(route)
                } else {
                    _ = navigator.openSettings(route)
                }
            },
            channelsAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsChannels) ?? false },
            // R16-15: Edit closes Home and pushes Scheduled tasks over the chat (GoatBotScreen.tsx:1042-1049).
            openScheduledTasks: { [weak workspace, weak state] in
                guard let workspace, let state, workspace.navigator.canOpen(.settingsScheduledTasks),
                      let page = GoatRoute.settingsPageRoute(.settingsScheduledTasks) else { return }
                state.openSettingsOverChat(page)
            },
            scheduledTasksAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsScheduledTasks) ?? false },
            openBotSettings: { [weak workspace, weak state] in
                guard let navigator = workspace?.navigator, navigator.canOpen(.settingsGoatBot),
                      let page = GoatRoute.settingsPageRoute(.settingsGoatBot) else { return }
                if let state, state.isHomePresented {
                    state.openSettingsOverChat(page)
                } else {
                    _ = navigator.navigate(page)
                }
            },
            botSettingsAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsGoatBot) ?? false },
            openMemory: { [weak workspace, weak state] in
                guard let workspace else { return }
                let envID = resolvedMemoryEnvID()
                let params: GoatRouteParams = envID.map { GoatRouteParams(["environmentId": $0]) } ?? .none
                guard let page = GoatRoute.settingsPageRoute(.settingsMemory, params),
                      workspace.navigator.registry.canDraw(page) else { return }
                if let state, state.isHomePresented {
                    state.openSettingsOverChat(page)
                } else {
                    _ = workspace.navigator.navigate(page)
                }
            },
            memoryAvailable: { [weak workspace] in
                guard let workspace else { return false }
                let envID = resolvedMemoryEnvID()
                let params: GoatRouteParams = envID.map { GoatRouteParams(["environmentId": $0]) } ?? .none
                guard let page = GoatRoute.settingsPageRoute(.settingsMemory, params) else { return false }
                return workspace.navigator.registry.canDraw(page)
            },
            openMachines: { [weak workspace, weak state] in
                guard let navigator = workspace?.navigator, navigator.canOpen(.settingsEnvironments),
                      let page = GoatRoute.settingsPageRoute(.settingsEnvironments) else { return }
                if let state, state.isHomePresented {
                    state.openSettingsOverChat(page)
                } else {
                    _ = navigator.navigate(page)
                }
            },
            machinesAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsEnvironments) ?? false },
            openPairMachine: { [weak workspace, weak state] in
                guard let navigator = workspace?.navigator, navigator.canOpen(.settingsEnvironmentNew),
                      let page = GoatRoute.settingsPageRoute(.settingsEnvironmentNew) else { return }
                if let state, state.isHomePresented {
                    state.openSettingsOverChat(page)
                } else {
                    _ = navigator.navigate(page)
                }
            },
            pairMachineAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsEnvironmentNew) ?? false }
        )
        navigation.openForgeLink = { [weak workspace, weak state] url in
            guard let workspace, let state else { return false }
            let machine = botMachineID?().flatMap { $0.isEmpty ? nil : $0 }
            @MainActor func openShared() -> Bool {
                workspace.openLink(url, context: machine.map { InAppWebLinkContext(environmentID: $0) }, openExternal: openURL)
            }
            @MainActor func show(_ route: GoatRoute) {
                dismissKeyboard()
                if state.isHomePresented { state.openSettingsOverChat(route) } else { workspace.navigator.navigate(route) }
            }
            guard SettingsPreferences.app.document.resolvedPullRequestLinksOpenInApp,
                  let issues = workspace.client as? any ForgeIssuesClientProtocol,
                  let destination = GoatBotForgeDestination.resolve(url, projects: issues.availableIssueProjects(), preferring: machine)
            else { return openShared() }
            switch destination {
            case .issue(let issue):
                let project = issue.project
                if let route = workspace.navigator.issueRoute(
                    issue.issue, environmentID: project.environmentId, projectID: project.projectId, workspaceRoot: project.workspaceRoot,
                    url: url, projects: [project]
                ) {
                    show(route)
                } else {
                    dismissKeyboard()
                    state.open(issue)
                }
            case .route(let route):
                guard ThreadGitPullRequestRouting.canOpen(route: route, navigator: workspace.navigator) else { return openShared() }
                show(route)
            }
            return true
        }
        navigation.pinSwitch = { [weak workspace] bot in workspace.flatMap { $0.botsTabModel.pinSwitch(for: bot, in: $0) } }
        navigation.setPinned = { [weak workspace] bot, pinned in
            if let workspace { workspace.botsTabModel.setPinned(pinned, bot: bot, in: workspace) }
        }
        navigation.fileOpener = { [weak workspace] ref in
            guard let navigator = workspace?.navigator, navigator.canOpen(.threadFile) else { return nil }
            return { [weak navigator] path, line in
                guard let navigator, navigator.canOpen(.threadFile) else { return }
                navigator.navigate(.threadFile(GoatFilesContext(ref), path: path, line: line))
            }
        }
        return navigation
    }

    /// The machine an artifact opens on: its machine id (its own, or the chat's). A name is never identity: machines can
    /// share or change names, so without an id nothing opens rather than another machine's artifact.
    static func artifactMachine(_ artifact: GoatBotArtifactRef, machines: [MachineSummary]) -> MachineSummary? {
        guard let id = artifact.machineID else { return nil }
        return machines.first { $0.id == id }
    }

    /// The machine's name for the viewer's subtitle and version line. The artifact's own label is used only when the machine
    /// has no name, and never when that label is just the machine id.
    static func artifactMachineLabel(_ artifact: GoatBotArtifactRef, machine: MachineSummary) -> String {
        let name = machine.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if !name.isEmpty { return name }
        let label = artifact.machineLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        if !label.isEmpty, label != machine.id, label != artifact.machineID { return label }
        return ""
    }

    @MainActor
    static func openExternal(_ url: URL) {
        #if canImport(UIKit)
        UIApplication.shared.open(url)
        #endif
    }

    /// Ends editing in the focused field, which takes the software keyboard down.
    @MainActor
    static func dismissKeyboard() {
        #if canImport(UIKit)
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        #endif
    }

    public var body: some View {
        if attached {
            chat
        } else {
            // P6G3-06: the route keeps RN's "GOAT Bot" title (Stack.tsx:815-819) over the notice.
            GoatUnattachedStateView(state: .goatBot)
                .navigationTitle("GOAT Bot")
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
        }
    }

    private var chat: some View {
        @Bindable var state = state
        return GoatBotChatView(viewModel: viewModel, isCoveredBySheet: state.isHomePresented)
            .environment(\.botFacesComeFromComputers, !(workspace.client is PreviewGoatCoreClient))
            .onAppear {
                isOnScreen = true
                models.sync(from: workspace.snapshot)
            }
            .onDisappear {
                isOnScreen = false
                ComposerDraftLifecycle.handleComposerDisappear(store: viewModel.draftStore)
            }
            // A page pushed over the chat hides it; it catches up when it shows again.
            .onChange(of: isOnScreen ? workspace.snapshotRevision : 0) { _, _ in
                guard isOnScreen else { return }
                models.sync(from: workspace.snapshot)
            }
            .onChange(of: workspace.loadPhase) { _, _ in
                models.sync(from: workspace.snapshot)
            }
            .onChange(of: viewModel.chatID) { _, _ in
                models.sync(from: workspace.snapshot, force: true)
            }
            .onChange(of: state.isHomePresented) { _, _ in
                models.sync(from: workspace.snapshot)
            }
            .sheet(isPresented: $state.isHomePresented, onDismiss: { [weak workspace] in
                state.homeDismissed(navigator: workspace?.navigator, workspace: workspace)
            }) {
                NavigationStack {
                    GoatBotRoutinesAndApprovalsView(viewModel: viewModel)
                        .goatBotChatLinks(viewModel)
                        .navigationTitle(viewModel.bot?.name ?? "")
                        #if os(iOS)
                        .navigationBarTitleDisplayMode(.inline)
                        #endif
                }
                // A sheet does not take this from the chat below it.
                .environment(\.botFacesComeFromComputers, !(workspace.client is PreviewGoatCoreClient))
                .presentationDetents([.large])
                .presentationDragIndicator(.visible)
            }
            .sheet(item: $state.issue) { destination in
                if let issues = workspace.client as? any ForgeIssuesClientProtocol {
                    GoatBotIssueSheet(destination: destination, client: issues) { state.issue = nil }
                }
            }
    }
}
