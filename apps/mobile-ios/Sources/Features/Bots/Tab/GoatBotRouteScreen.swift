import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Route-local state of the GoatBot screen: RN keeps the bot Home sheet open state on GoatBotScreen
/// (`homeOpen`, GoatBotScreen.tsx:300,344-351).
@Observable
@MainActor
final class GoatBotRouteState {
    var isHomePresented = false
    /// A Settings page asked for from Home, pushed over the chat once the sheet has gone so Back returns to this bot
    /// (RN settingsOnDismiss, GoatBotScreen.tsx:705-720).
    var settingsOnDismiss: GoatRoute?

    /// Closes Home and keeps the page for when the sheet has gone.
    func openSettingsOverChat(_ page: GoatRoute) {
        settingsOnDismiss = page
        isHomePresented = false
    }

    /// RN sheetGone: pushes the page Home asked for, once.
    func homeDismissed(navigator: GoatNavigator?) {
        guard let page = settingsOnDismiss else { return }
        settingsOnDismiss = nil
        navigator?.navigate(page)
    }
}

/// The `GoatBot` route (RN `Stack.tsx` GoatBot, pushed from BotsTabScreen.tsx:495-510): GoatBotChatView on the
/// workspace's data source. The preview client gets the preview bot service; any other client gets the shipping
/// service. A member bot id opens that bot once the roster has loaded; no id opens the main bot (the first listed).
public struct GoatBotRouteScreen: View {
    @State private var viewModel: GoatBotFullViewModel
    @State private var state: GoatBotRouteState
    private let attached: Bool
    private let workspace: WorkspaceViewModel

    public init(route: GoatRoute, workspace: WorkspaceViewModel) {
        let state = GoatBotRouteState()
        _state = State(initialValue: state)
        attached = Self.isAttached(workspace.client)
        self.workspace = workspace
        let model = GoatBotFullViewModel(
            service: Self.service(for: workspace.client),
            navigation: Self.navigation(workspace: workspace, state: state, openURL: Self.openExternal)
        )
        Self.request(route, on: model)
        model.deferHomeLoad = true
        model.seed(from: workspace.snapshot)
        model.triggerSources = Self.triggerSources(workspace.snapshot)
        model.loadAvatar = { [client = workspace.client] env, path in
            if let botCalls = client as? any GoatBotClientCalls {
                return try await botCalls.goatBotLoadAvatar(environmentID: env, path: path)
            }
            return try await client.loadSettingsBotAvatar(environmentID: env, path: path)
        }
        model.onRetryWorkspaceRefresh = { [weak workspace] in
            await workspace?.refresh()
        }
        _viewModel = State(initialValue: model)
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
                    title: thread.title,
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
        openURL: @escaping @MainActor (URL) -> Void
    ) -> GoatBotFullNavigation {
        var navigation = GoatBotFullNavigation(
            openArtifact: { [weak workspace] artifact in
                // RN opens nothing without the chat's machine (environmentId === null).
                guard let workspace, workspace.navigator.canOpen(.artifactViewer),
                      let machine = GoatBotRouteScreen.artifactMachine(artifact, machines: workspace.snapshot?.machines ?? []) else { return }
                workspace.navigator.navigate(ArtifactViewerDestination.route(for: ArtifactViewerRoute(
                    machineID: machine.id,
                    machineLabel: artifact.machineLabel,
                    artifactID: artifact.artifactID,
                    version: artifact.version
                )))
            },
            openThread: { [weak workspace] threadID in workspace?.openThread(id: threadID) },
            openURL: openURL,
            // RN puts the keyboard away before Home opens, so the sheet never opens over it (GoatBotScreen.tsx:344-351).
            openHome: { [weak state] in
                dismissKeyboard()
                state?.isHomePresented = true
            },
            openChannels: { [weak workspace] in
                guard let navigator = workspace?.navigator, navigator.canOpen(.settingsChannels),
                      let route = GoatRoute.settingsPageRoute(.settingsChannels) else { return }
                _ = navigator.openSettings(route)
            },
            channelsAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsChannels) ?? false },
            // R16-15: Edit closes Home and pushes Scheduled tasks over the chat (GoatBotScreen.tsx:1042-1049).
            openScheduledTasks: { [weak workspace, weak state] in
                guard let workspace, let state, workspace.navigator.canOpen(.settingsScheduledTasks),
                      let page = GoatRoute.settingsPageRoute(.settingsScheduledTasks) else { return }
                state.openSettingsOverChat(page)
            },
            scheduledTasksAvailable: { [weak workspace] in workspace?.navigator.canOpen(.settingsScheduledTasks) ?? false }
        )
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
        return GoatBotChatView(viewModel: viewModel)
            .onChange(of: workspace.snapshot?.threads) { _, _ in
                viewModel.triggerSources = Self.triggerSources(workspace.snapshot)
            }
            .onChange(of: workspace.snapshot?.machines) { _, _ in
                viewModel.triggerSources = Self.triggerSources(workspace.snapshot)
            }
            .sheet(isPresented: $state.isHomePresented, onDismiss: { [weak workspace] in
                state.homeDismissed(navigator: workspace?.navigator)
            }) {
                NavigationStack {
                    GoatBotRoutinesAndApprovalsView(viewModel: viewModel)
                        .navigationTitle(viewModel.bot?.name ?? "")
                        #if os(iOS)
                        .navigationBarTitleDisplayMode(.inline)
                        #endif
                }
                .presentationDetents([.large])
                .presentationDragIndicator(.visible)
            }
    }
}
