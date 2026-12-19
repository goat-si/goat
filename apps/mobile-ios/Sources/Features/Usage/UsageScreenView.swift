import SwiftUI

/// Pushed Usage card. React Native `UsageRouteScreen.tsx:475-490` title "Usage", with the system back button
/// and pull-to-refresh instead of a custom header (`UsageRouteScreen.tsx:530-547`).
public struct UsageScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: UsageViewModel
    private let onOpenConnections: () -> Void
    private let onStartThread: () -> Void
    private let onOpenUsageAccount: (String) -> Void
    private let onSelectMachine: (UsageMachineLedgerRow) -> Void
    private let onManageChatGPTUsage: () -> Void

    public init(
        viewModel: UsageViewModel,
        onOpenConnections: @escaping () -> Void = {},
        onStartThread: @escaping () -> Void = {},
        onOpenUsageAccount: @escaping (String) -> Void = { _ in },
        onSelectMachine: @escaping (UsageMachineLedgerRow) -> Void,
        onManageChatGPTUsage: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.onOpenConnections = onOpenConnections
        self.onStartThread = onStartThread
        self.onOpenUsageAccount = onOpenUsageAccount
        self.onSelectMachine = onSelectMachine
        self.onManageChatGPTUsage = onManageChatGPTUsage
    }

    public var body: some View {
        VStack(spacing: 0) {
            Picker("Usage", selection: Binding(
                get: { viewModel.tab },
                set: { viewModel.selectTab($0) }
            )) {
                ForEach(viewModel.tabOptions) { option in
                    Text(option.label).tag(option.value)
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 12)
            .accessibilityLabel("Usage")

            switch viewModel.tab {
            case .fleet:
                UsageFleetPane(
                    viewModel: viewModel,
                    onOpenConnections: onOpenConnections,
                    onStartThread: onStartThread
                )
            case .limits:
                UsageLimitsPane(viewModel: viewModel, onOpenUsageAccount: onOpenUsageAccount)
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

private func usageFilterPlacement() -> ToolbarItemPlacement {
    #if os(iOS)
    .topBarTrailing
    #else
    .automatic
    #endif
}

struct UsageEnvironmentMenu: View {
    @Bindable var viewModel: UsageViewModel

    var body: some View {
        Menu {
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
        } label: {
            Image(systemName: viewModel.allEnvironmentsSelected
                ? "line.3.horizontal.decrease"
                : "line.3.horizontal.decrease.circle.fill")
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
