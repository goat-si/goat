import SwiftUI

/// Machines (SettingsEnvironmentsRouteScreen.tsx:60-411). System inset-grouped list.
/// The RN row stays collapsed (expanded is false at :390): Remove lives in the machine's detail page
/// (SettingsEnvironmentDetailRouteScreen.tsx:290-296), never on this list.
/// The diagnostics banner is omitted: MachineSummary has no connectionError string (:179-188). Try again stays for an auth-expired machine.
public struct SettingsMachinesPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsMachinesViewModel
    private let fleet: SettingsFleetSheetPresenter?
    private let fleetSheet: SettingsFleetSheetBuilder?

    public init(model: SettingsMachinesViewModel, fleet: SettingsFleetSheetPresenter? = nil, fleetSheet: SettingsFleetSheetBuilder? = nil) {
        self.model = model
        self.fleet = fleet
        self.fleetSheet = fleetSheet
    }

    public var body: some View {
        List {
            if model.offlineHubRecoveryState.kind != .none {
                Section {
                    OfflineHubRecoveryBannerView(
                        catalogReady: model.catalogReady,
                        environments: model.offlineHubRecoveryEnvironments,
                        preferredHubId: model.resolvedPreferredHubID,
                        activeHubId: model.activeStandbyHubID,
                        failedOver: model.hubFailedOver,
                        immediate: true,
                        onSwitchToMachine: { model.switchToStandbyMachine($0) },
                        onPromoteToHub: { model.promoteToHub($0) }
                    )
                    .listRowInsets(EdgeInsets())
                    .listRowBackground(Color.clear)
                }
            }
            if model.showsEmptyHeader {
                Section {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(model.emptyTitle).font(.body).foregroundStyle(palette.foreground.color)
                        Text(model.emptyDetail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(Color.clear)
                }
            }
            // No empty section when neither row applies (SettingsEnvironmentsRouteScreen.tsx:164-198).
            if model.showsPairing || model.retryMachineID != nil {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            Section {
                if model.showsPairing {
                    Button(action: model.openPairing) {
                        SettingsHostValueRow(title: model.localizedPairingLabel(locale: effectiveLocale), value: model.pairingHubLabel, showsChevron: true)
                    }
                    .disabled(!model.pairingEnabled)
                    .listRowBackground(palette.card.color)
                }
                if model.retryMachineID != nil {
                    Button(action: { Task { await model.reconnectRetry() } }) {
                        Text(model.localizedRetryTitle(locale: effectiveLocale)).font(.body).foregroundStyle(palette.foreground.color)
                    }
                    .listRowBackground(palette.card.color)
                }
            }
            }
            if model.showsHubCard {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            Text(SettingsMachineCopy.hubBadge)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.screen.color)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(palette.foreground.color, in: Capsule())
                            Text(model.hubLabel).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color).lineLimit(1)
                        }
                        Text(model.hubCopy).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(palette.card.color)
                }
            }
            if model.showsFleet {
                Section {
                    Group {
                        if model.fleetOpens {
                            Button(action: model.openFleet) { fleetSummary }
                        } else {
                            // No fleet sheet yet: a summary, never another sheet in its place.
                            fleetSummary.accessibilityElement(children: .combine)
                        }
                    }
                    .accessibilityLabel(model.fleetAccessibilityLabel)
                    .listRowBackground(palette.card.color)
                }
            }
            if !model.rows.isEmpty {
                Section {
                    ForEach(model.rows) { row in
                        Button { model.openDetail(row.id) } label: {
                            SettingsMachineRowLabel(row: row)
                        }
                        .accessibilityLabel(row.accessibilityLabel)
                        .listRowBackground(palette.card.color)
                    }
                }
            }
            if model.showsAdvanced {
                Section {
                    Button(action: model.openAddAnother) {
                        SettingsHostValueRow(title: model.pairAnotherTitle, value: nil, showsChevron: true)
                    }
                    .listRowBackground(palette.card.color)
                } header: {
                    Text(model.advancedTitle)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(nil)
                }
            }
            if let execution = model.hostExecution {
                SettingsHostExecutionSection(execution: execution, select: { id in Task { await model.selectExecution(id) } }, reset: { Task { await model.resetExecutionToLastUsed() } })
            }
            if let routing = model.pullRequestRouting {
                SettingsPullRequestRoutingSection(routing: routing, toggle: model.toggleRoutingExpanded) { id, permission in
                    Task { await model.selectRouting(environmentID: id, permission: permission) }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(SettingsRouteName.settingsEnvironments.localizedTitle(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        .toolbar {
            if model.showsPairing {
                ToolbarItem(placement: .primaryAction) {
                    Button(action: model.openPairing) {
                        Image(systemName: "plus")
                    }
                    .disabled(!model.pairingEnabled)
                    .accessibilityLabel(
                        model.localizedPairingLabel(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                    )
                }
            }
        }
        .alert(model.routingSaveAlert?.title ?? "", isPresented: routingAlertPresented) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) { model.dismissRoutingAlert() }
        } message: {
            Text(model.routingSaveAlert?.message ?? "")
        }
        .sheet(isPresented: fleetPresented, onDismiss: { fleet?.didDismiss() }) {
            if let fleet, let fleetSheet {
                fleetSheet { action in fleet.runAfterDismiss(action) }
            }
        }
        .task { await model.load() }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                .throttle(for: .milliseconds(250), scheduler: DispatchQueue.main, latest: true)
        ) { _ in
            Task { await model.refreshMachinesIfChanged() }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatMachineDeviceOverridesDidChange)
                .receive(on: DispatchQueue.main)
        ) { _ in
            model.syncPreferredHubFromOverrides()
        }
    }

    /// RN MachinePill + "{online}/{total} online" (SettingsEnvironmentsRouteScreen.tsx:241-255): the pill's chevron
    /// shows it opens the fleet sheet; without the sheet it is a plain summary.
    private var fleetSummary: some View {
        HStack(spacing: 6) {
            Text(model.hubLabel).font(.body).foregroundStyle(palette.foreground.color)
            if model.fleetOpens {
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            Spacer()
            Text(model.onlineSummary).font(.caption).foregroundStyle(palette.foregroundMuted.color)
        }
        .contentShape(Rectangle())
    }

    private var fleetPresented: Binding<Bool> {
        Binding(get: { fleet?.isPresented ?? false }, set: { fleet?.isPresented = $0 })
    }

    private var routingAlertPresented: Binding<Bool> {
        Binding(get: { model.routingSaveAlert != nil }, set: { if !$0 { model.dismissRoutingAlert() } })
    }
}

struct SettingsHostValueRow: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let value: String?
    let showsChevron: Bool

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.body).foregroundStyle(palette.foreground.color)
                if let value, !value.isEmpty {
                    Text(value).font(.subheadline).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            if showsChevron {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
    }
}

struct SettingsMachineRowLabel: View {
    @Environment(\.goatPalette) private var palette
    let row: SettingsMachineRowModel

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Circle().fill((row.isConnected ? palette.statusOnline : palette.iconMuted).color).frame(width: 8, height: 8).accessibilityHidden(true)
                    Text(row.label).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color).lineLimit(1)
                    if row.showsHubBadge {
                        Text(SettingsMachineCopy.hubBadge)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(palette.screen.color)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(palette.foreground.color, in: Capsule())
                    }
                }
                if !row.address.isEmpty {
                    Text(row.address).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                }
                Text(row.statusText).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
            }
            Spacer(minLength: 8)
            Image(systemName: "chevron.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
    }
}

struct SettingsHostExecutionSection: View {
    @Environment(\.goatPalette) private var palette
    let execution: SettingsHostExecutionPresentation
    let select: (String) -> Void
    let reset: () -> Void

    var body: some View {
        Section {
            if let update = execution.updateMessage {
                Text(update).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            }
            ForEach(execution.choices) { choice in
                Button { select(choice.id) } label: {
                    HStack {
                        Text(choice.label).font(.body).foregroundStyle(palette.foreground.color)
                        Spacer()
                        if execution.selectedID == choice.id {
                            Image(systemName: "checkmark").foregroundStyle(palette.foreground.color).accessibilityHidden(true)
                        }
                    }
                }
                .disabled(execution.disabled)
                .listRowBackground(palette.groupedCard.color)
            }
            if execution.showsReset {
                Button(action: reset) {
                    Text(execution.resetTitle).font(.body).foregroundStyle(palette.foreground.color)
                }
                .disabled(execution.disabled)
                .listRowBackground(palette.groupedCard.color)
            }
            if let failure = execution.failureMessage {
                Text(failure).font(.subheadline).foregroundStyle(palette.danger.color)
                    .accessibilityAddTraits(.isStaticText)
                    .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(execution.title)
        }
    }
}

struct SettingsPullRequestRoutingSection: View {
    @Environment(\.goatPalette) private var palette
    let routing: SettingsPullRequestRoutingPresentation
    let toggle: (String) -> Void
    let select: (String, SettingsPullRequestRoutingPermission) -> Void

    var body: some View {
        Section {
            ForEach(routing.rows) { row in
                Button { toggle(row.id) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text(row.label).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                            Spacer()
                            Text(row.valueLabel).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                            Image(systemName: row.expanded ? "chevron.up" : "chevron.down")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        Text(row.subtitle).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                    }
                }
                .accessibilityLabel(row.accessibilityLabel)
                .listRowBackground(palette.groupedCard.color)
                if row.expanded {
                    ForEach(row.options) { option in
                        Button { select(row.id, option.id) } label: {
                            HStack {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(option.label).font(.body).foregroundStyle(palette.foreground.color)
                                    Text(option.detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                                }
                                Spacer()
                                if option.selected {
                                    Image(systemName: "checkmark").foregroundStyle(palette.foreground.color).accessibilityHidden(true)
                                }
                            }
                        }
                        .disabled(!option.enabled)
                        .listRowBackground(palette.groupedCard.color)
                    }
                }
            }
            Text(routing.footer).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                .listRowBackground(Color.clear)
        } header: {
            Text(routing.title)
        }
    }
}
