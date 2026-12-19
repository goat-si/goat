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
}

/// The `GoatBot` route (RN `Stack.tsx` GoatBot, pushed from BotsTabScreen.tsx:495-510): GoatBotChatView on the
/// workspace's data source. The preview client gets the preview bot service; any other client gets the shipping
/// service. A member bot id opens that bot once the roster has loaded; no id opens the main bot (the first listed).
public struct GoatBotRouteScreen: View {
    @State private var viewModel: GoatBotFullViewModel
    @State private var state: GoatBotRouteState
    private let botID: String?
    private let attached: Bool

    public init(route: GoatRoute, workspace: WorkspaceViewModel) {
        if case .goatBot(let botId, _) = route {
            botID = botId
        } else {
            botID = nil
        }
        let state = GoatBotRouteState()
        _state = State(initialValue: state)
        attached = Self.isAttached(workspace.client)
        _viewModel = State(initialValue: GoatBotFullViewModel(
            service: Self.service(for: workspace.client),
            navigation: Self.navigation(workspace: workspace, state: state, openURL: Self.openExternal)
        ))
    }

    static func service(for client: any GoatCoreClientProtocol) -> any GoatBotFullServicing {
        client is PreviewGoatCoreClient ? PreviewGoatBotFullService() : ClientGoatBotFullService(client: client)
    }

    /// Whether the client can serve GOAT Bot at all: the preview client, or one that provides the bot calls.
    static func isAttached(_ client: any GoatCoreClientProtocol) -> Bool {
        client is PreviewGoatCoreClient || client is any GoatBotClientCalls
    }

    /// What the chat's controls open. Home shows the bot Home sheet, Open thread selects the thread the way RN's
    /// `onSelectThread` does (GoatBotScreen.tsx:1286), Open PR hands the link to the system, and Channels opens its
    /// Settings page only once that page is registered. Artifacts keep the screen's default until the artifact viewer
    /// route is registered.
    static func navigation(
        workspace: WorkspaceViewModel,
        state: GoatBotRouteState,
        openURL: @escaping @MainActor (URL) -> Void
    ) -> GoatBotFullNavigation {
        GoatBotFullNavigation(
            openThread: { [weak workspace] threadID in workspace?.openThread(id: threadID) },
            openURL: openURL,
            openHome: { [weak state] in state?.isHomePresented = true },
            openChannels: { [weak workspace] in
                guard let navigator = workspace?.navigator, navigator.canOpen(.settingsChannels),
                      let route = GoatRoute.settingsPageRoute(.settingsChannels) else { return }
                _ = navigator.openSettings(route)
            }
        )
    }

    @MainActor
    static func openExternal(_ url: URL) {
        #if canImport(UIKit)
        UIApplication.shared.open(url)
        #endif
    }

    public var body: some View {
        if attached {
            chat
        } else {
            GoatUnattachedStateView(state: .goatBot)
        }
    }

    private var chat: some View {
        @Bindable var state = state
        return GoatBotChatView(viewModel: viewModel)
            .onChange(of: viewModel.bots.map(\.id)) { _, ids in
                guard let botID, ids.contains(botID), viewModel.bot?.id != botID else { return }
                viewModel.open(botID: botID)
            }
            .sheet(isPresented: $state.isHomePresented) {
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
