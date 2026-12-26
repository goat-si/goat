import SwiftUI

/// Decision list call a GOAT client provides once the decision-items transport lands (RN
/// `serverEnvironment.decisionItems`, SettingsDecisionInboxRouteScreen.tsx:131). A client that conforms gets the call
/// forwarded; the default fails closed with `coreBindingNotAttached`.
public protocol DecisionHistoryClientCalls: Sendable {
    func decisionHistoryItems(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage
}

public extension DecisionHistoryClientCalls {
    func decisionHistoryItems(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDecisions(\(environmentID))")
    }
}

private struct UnattachedDecisionHistoryCalls: DecisionHistoryClientCalls {}

/// The shipping decision history service. Targets are the connected machines the workspace knows (the native
/// counterpart of RN's local `savedConnectionsById` / `selectedTargets`, SettingsDecisionInboxRouteScreen.tsx:62-71),
/// so a network failure never reads as "no machines" and offline hosts surface the disconnected state instead of
/// stale open-only lists. Each machine's list forwards to `DecisionHistoryRPCClientCalls` (`decision.list`) first,
/// falling back to `DecisionHistoryClientCalls` for test doubles.
public struct ClientDecisionHistoryService: DecisionHistoryService {
    private let rpcCalls: (any DecisionHistoryRPCClientCalls)?
    private let legacyCalls: any DecisionHistoryClientCalls
    private let machines: @MainActor @Sendable () -> [MachineSummary]

    public init(client: any GoatCoreClientProtocol, machines: @escaping @MainActor @Sendable () -> [MachineSummary]) {
        rpcCalls = client as? any DecisionHistoryRPCClientCalls
        legacyCalls = (client as? any DecisionHistoryClientCalls) ?? UnattachedDecisionHistoryCalls()
        self.machines = machines
    }

    public func loadTargets() async -> DecisionHistoryTargets {
        let known = await machines()
        let connected = known.filter { !inboxMachineIsOffline($0.status) }
        return DecisionHistoryTargets(
            hasPairedMachines: !known.isEmpty,
            environments: connected.map { DecisionHistoryEnvironment(id: $0.id, label: $0.name) }
        )
    }

    public func loadDecisions(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        if let rpcCalls {
            return try await rpcCalls.listDecisionHistory(
                environmentID: environmentID,
                includeClosed: includeClosed,
                limit: limit
            )
        }
        return try await legacyCalls.decisionHistoryItems(
            environmentID: environmentID,
            includeClosed: includeClosed,
            limit: limit
        )
    }
}

/// What the route draws for the workspace's load state. RN reads saved connections from local storage
/// (SettingsDecisionInboxRouteScreen.tsx:62-71), so its list never says "pair a machine" while a host is down.
/// Natively the known machines come from the loaded workspace snapshot, so the history opens only on a loaded
/// workspace: before that the route waits, and a failed load shows that error with Retry.
public enum DecisionInboxRouteContent: Equatable, Sendable {
    /// The client has no decision calls: the not-attached notice, whatever the workspace state.
    case unattached
    case waiting
    case failed(String)
    case history
}

/// The `SettingsDecisionInbox` route (RN `navigation.navigate("SettingsDecisionInbox")` from the Inbox clock,
/// InboxTabScreen.tsx:384-387): DecisionHistoryScreenView (#6528) on the workspace's data source. The preview client
/// gets the preview service; any other client gets the shipping one. Pair machine shows only once Add Environment
/// is registered.
public struct DecisionInboxRouteScreen: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: DecisionHistoryViewModel
    private let workspace: WorkspaceViewModel

    public init(workspace: WorkspaceViewModel) {
        self.init(workspace: workspace, viewModel: DecisionHistoryViewModel(service: Self.service(for: workspace)))
    }

    init(workspace: WorkspaceViewModel, viewModel: DecisionHistoryViewModel) {
        _viewModel = State(initialValue: viewModel)
        self.workspace = workspace
    }

    static func content(for loadState: WorkspaceLoadState, attached: Bool = true) -> DecisionInboxRouteContent {
        guard attached else { return .unattached }
        return switch loadState {
        case .idle, .loading: .waiting
        case .failed(let message): .failed(message)
        case .loaded: .history
        }
    }

    /// Whether the client can list decisions: the preview client, or one that provides the decision calls.
    static func isAttached(_ client: any GoatCoreClientProtocol) -> Bool {
        client is PreviewGoatCoreClient
            || client is any DecisionHistoryRPCClientCalls
            || client is any DecisionHistoryClientCalls
    }

    static func service(for workspace: WorkspaceViewModel) -> any DecisionHistoryService {
        if workspace.client is PreviewGoatCoreClient { return PreviewDecisionHistoryService() }
        return ClientDecisionHistoryService(client: workspace.client) { [weak workspace] in
            workspace?.snapshot?.machines ?? []
        }
    }

    public var body: some View {
        switch Self.content(for: workspace.loadState, attached: Self.isAttached(workspace.client)) {
        case .unattached:
            waitingOrFailed { GoatUnattachedStateView(state: .decisionInbox) }
        case .waiting:
            waitingOrFailed { GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading decisions"), rowCount: 3) }
        case .failed(let message):
            waitingOrFailed {
                GoatErrorStateView(
                    title: GoatL10n.sourceText("Decisions unavailable"),
                    message: GoatCoreErrorText.shown(message),
                    onRetry: { [workspace] in Task { await workspace.refresh() } }
                )
            }
        case .history:
            history
        }
    }

    private var history: DecisionHistoryScreenView {
        var screen = DecisionHistoryScreenView(
            viewModel: viewModel,
            onPairMachine: pairMachine,
            onOpenThread: openThread,
            reloadTrigger: machineStatusSignature
        )
        let routes = InboxRoutes.workspaceDefault(workspace)
        screen.links = { InboxMarkdownLinks(routes: routes, threadID: $0.threadID, machineID: $0.machineID) }
        return screen
    }

    /// The same screen chrome DecisionHistoryScreenView draws (title, inline bar, screen background).
    private func waitingOrFailed<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        content()
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(DecisionHistoryRules.title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
    }

    private var pairMachine: (() -> Void)? {
        Self.pairMachine(workspace.navigator)
    }

    private var openThread: (String, String?) -> Void {
        InboxRoutes.workspaceDefault(workspace).openThread
    }

    private var machineStatusSignature: String {
        workspace.machines.map { "\($0.id):\($0.status.rawValue)" }.joined(separator: ",")
    }

    /// P7T1a-08: RN pushes Add Environment with intent hub over the decision history
    /// (SettingsDecisionInboxRouteScreen.tsx:87, `navigate("SettingsEnvironmentNew", { intent: "hub" })`).
    static func pairMachine(_ navigator: GoatNavigator) -> (() -> Void)? {
        guard navigator.canOpen(.settingsEnvironmentNew),
              let route = GoatRoute.settingsPageRoute(.settingsEnvironmentNew, GoatRouteParams(["intent": "hub"])) else { return nil }
        return { navigator.navigate(route) }
    }
}
