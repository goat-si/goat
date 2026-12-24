import SwiftUI

/// Pushed Usage card. React Native `UsageRouteScreen.tsx:475-490` title "Usage", with the system back button
/// and pull-to-refresh instead of a custom header (`UsageRouteScreen.tsx:530-547`).
public struct UsageScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable public var viewModel: UsageViewModel
    private var fleetLimits: UsageFleetLimitsFeed?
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

    /// Limits shows what the fleet reports through this feed.
    func followingFleetLimits(_ feed: UsageFleetLimitsFeed?) -> UsageScreenView {
        var view = self
        view.fleetLimits = feed
        return view
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Group {
            switch viewModel.tab {
            case .fleet:
                UsageFleetPane(
                    viewModel: viewModel,
                    onOpenConnections: onOpenConnections,
                    onStartThread: onStartThread
                )
            case .limits:
                UsageLimitsPane(viewModel: viewModel, fleetLimits: fleetLimits, onOpenUsageAccount: onOpenUsageAccount, canOpenUsageAccount: canOpenUsageAccount)
            case .usage:
                UsageTokensPane(viewModel: viewModel, onSelectMachine: onSelectMachine, onManageChatGPTUsage: onManageChatGPTUsage)
            }
        }
        .background(palette.screen.color)
        .navigationTitle(GoatL10n.string(.usageTitle, locale: effectiveLocale))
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
        .onDisappear { viewModel.cancelPendingLoad() }
    }
}

/// RN UsageRouteScreen.tsx:513-530 places the selector inside the scrolling content.
struct UsageTabPicker: View {
    @Environment(\.locale) private var locale
    @Bindable var viewModel: UsageViewModel
    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let usageTitle = GoatL10n.string(.usageTitle, locale: effectiveLocale)
        Picker(usageTitle, selection: Binding(get: { viewModel.tab }, set: { viewModel.selectTab($0) })) {
            ForEach(viewModel.tabOptions) { option in
                let label = option.value == .fleet
                    ? GoatL10n.string(.fleetTitle, locale: effectiveLocale)
                    : option.label
                Text(label).tag(option.value)
            }
        }
        .pickerStyle(.segmented)
        .accessibilityLabel(usageTitle)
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
    @Environment(\.locale) private var locale
    @Bindable var viewModel: UsageViewModel

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let allMachinesLabel = GoatL10n.string(.machinesAll, locale: effectiveLocale)
        let offlineLabel = GoatL10n.string(.commonOffline, locale: effectiveLocale)
        Menu {
            Section(GoatL10n.sourceText("Environments")) {
                Button {
                    viewModel.selectAllEnvironments()
                } label: {
                    if viewModel.allEnvironmentsSelected {
                        Label(GoatL10n.sourceText("All environments"), systemImage: "checkmark")
                    } else {
                        Text(GoatL10n.sourceText("All environments"))
                    }
                }
                if viewModel.showsAllMachines {
                    Button {
                        viewModel.selectAllMachines()
                    } label: {
                        if viewModel.allMachinesSelected {
                            Label(allMachinesLabel, systemImage: "checkmark")
                        } else {
                            Text(allMachinesLabel)
                        }
                        Text(GoatL10n.sourceText("Every machine a connected host reaches"))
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
                        if !peer.online { Text(offlineLabel) }
                    }
                }
            }
        } label: {
            Image(systemName: viewModel.allEnvironmentsSelected
                ? "line.3.horizontal.decrease"
                : "line.3.horizontal.decrease.circle.fill")
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel(GoatL10n.sourceText("Filter usage environments"))
    }
}

#if DEBUG
#Preview {
    NavigationStack {
        UsageScreenView(viewModel: UsageViewModel(service: PreviewUsageService()), onSelectMachine: { _ in }, onManageChatGPTUsage: {})
    }
}
#endif
