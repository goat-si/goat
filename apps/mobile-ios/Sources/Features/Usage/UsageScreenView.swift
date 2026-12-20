import SwiftUI

/// Pushed Usage card. React Native `UsageRouteScreen.tsx:475-490` title "Usage", with the system back button
/// and pull-to-refresh instead of a custom header (`UsageRouteScreen.tsx:530-547`).
public struct UsageScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: UsageViewModel
    private let onOpenConnections: () -> Void
    private let onStartThread: () -> Void
    private let onOpenUsageAccount: (SettingsRouteRequest) -> Void
    private let canOpenUsageAccount: () -> Bool
    private let onSelectMachine: (UsageMachineLedgerRow) -> Void
    private let onManageChatGPTUsage: () -> Void

    public init(
        viewModel: UsageViewModel,
        onOpenConnections: @escaping () -> Void = {},
        onStartThread: @escaping () -> Void = {},
        onOpenUsageAccount: @escaping (SettingsRouteRequest) -> Void = { _ in },
        canOpenUsageAccount: @escaping () -> Bool = { false },
        onSelectMachine: @escaping (UsageMachineLedgerRow) -> Void,
        onManageChatGPTUsage: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.onOpenConnections = onOpenConnections
        self.onStartThread = onStartThread
        self.onOpenUsageAccount = onOpenUsageAccount
        self.canOpenUsageAccount = canOpenUsageAccount
        self.onSelectMachine = onSelectMachine
        self.onManageChatGPTUsage = onManageChatGPTUsage
    }

    public var body: some View {
        Group {
            switch viewModel.tab {
            case .fleet:
                UsageFleetPane(
                    viewModel: viewModel,
                    onOpenConnections: onOpenConnections,
                    onStartThread: onStartThread
                )
            case .limits:
                UsageLimitsPane(viewModel: viewModel, onOpenUsageAccount: onOpenUsageAccount, canOpenUsageAccount: canOpenUsageAccount)
            case .usage:
                UsageTokensPane(viewModel: viewModel, onSelectMachine: onSelectMachine, onManageChatGPTUsage: onManageChatGPTUsage)
            }
        }
        .background(palette.screen.color)
        .navigationTitle("Usage")
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            if viewModel.showsEnvironmentFilter {
                ToolbarItem(placement: usageFilterPlacement()) {
                    UsageEnvironmentMenu(viewModel: viewModel)
                }
            }
        }
        .task { await viewModel.loadIfNeeded() }
    }
}

/// RN UsageRouteScreen.tsx:513-530 places the selector inside the scrolling content.
struct UsageTabPicker: View {
    @Bindable var viewModel: UsageViewModel
    var body: some View {
        Picker("Usage", selection: Binding(get: { viewModel.tab }, set: { viewModel.selectTab($0) })) {
            ForEach(viewModel.tabOptions) { option in Text(option.label).tag(option.value) }
        }
        .pickerStyle(.segmented)
        .accessibilityLabel("Usage")
    }
}

private func usageFilterPlacement() -> ToolbarItemPlacement {
    #if os(iOS)
    .topBarTrailing
    #else
    .automatic
    #endif
}

struct UsageEnvironmentMenu: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: UsageViewModel

    var body: some View {
        Menu {
            Section("Environments") {
                Button {
                    viewModel.selectAllEnvironments()
                } label: {
                    if viewModel.allEnvironmentsSelected {
                        Label("All environments", systemImage: "checkmark")
                    } else {
                        Text("All environments")
                    }
                }
                if viewModel.showsAllMachines {
                    Button {
                        viewModel.selectAllMachines()
                    } label: {
                        if viewModel.allMachinesSelected {
                            Label("All machines", systemImage: "checkmark")
                        } else {
                            Text("All machines")
                        }
                        Text("Every machine a connected host reaches")
                    }
                }
                ForEach(viewModel.snapshot.environments) { environment in
                    Button {
                        viewModel.toggleEnvironment(environment.id)
                    } label: {
                        if viewModel.environmentIsOn(environment.id) {
                            Label(environment.label, systemImage: "checkmark")
                        } else {
                            Text(environment.label)
                        }
                        Text(usageEnvironmentSubtitle(environment, refreshing: viewModel.isRefreshing || viewModel.isLoading))
                    }
                }
                ForEach(viewModel.snapshot.peers) { peer in
                    Button {
                        viewModel.selectPeer(peer)
                    } label: {
                        if viewModel.selectedPeer == peer || (viewModel.allEnvironmentsSelected && viewModel.tab == .limits) {
                            Label(peer.name.isEmpty ? peer.id : peer.name, systemImage: "checkmark")
                        } else {
                            Text(peer.name.isEmpty ? peer.id : peer.name)
                        }
                        if !peer.online { Text("Offline") }
                    }
                }
            }
        } label: {
            Image(systemName: viewModel.allEnvironmentsSelected
                ? "line.3.horizontal.decrease"
                : "line.3.horizontal.decrease.circle.fill")
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel("Filter usage environments")
    }
}

#if DEBUG
#Preview {
    NavigationStack {
        UsageScreenView(viewModel: UsageViewModel(service: PreviewUsageService()), onSelectMachine: { _ in }, onManageChatGPTUsage: {})
    }
}
#endif
