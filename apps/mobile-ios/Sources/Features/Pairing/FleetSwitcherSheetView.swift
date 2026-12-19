import SwiftUI

/// Local search and health filter of the Machines sheet. Never persisted; closing resets both
/// (FleetSwitcherSheet.tsx:95-96,124-128).
public struct FleetSwitcherSheetState: Sendable, Equatable {
    public var query: String = ""
    public var filter: FleetHealthFilter = .all

    public init(query: String = "", filter: FleetHealthFilter = .all) {
        self.query = query
        self.filter = filter
    }

    public mutating func reset() {
        query = ""
        filter = .all
    }
}

/// The Machines sheet (RN `FleetSwitcherSheet`). Every machine pill opens it; the caller decides what a
/// selection does (tabs select and close, Settings › Machines opens the machine). There is no context menu
/// and no swipe action on rows (FleetSwitcherSheet.tsx:201-270).
public struct FleetSwitcherSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @State private var sheetState = FleetSwitcherSheetState()
    @State private var pendingHubPrompt: FleetHubPrompt?

    public let machines: [FleetMachineSummary]
    public let selectedEnvironmentId: String?
    public let hubEnvironmentId: String?
    public let pinnedIds: [String]
    public let recentIds: [String]
    public let allowAllOption: Bool
    public let preserveOrder: Bool
    public let onSelectMachine: (String?) -> Void
    public let onSetHub: ((String) -> Void)?
    public let onTogglePin: ((String) -> Void)?
    public let onPairMachine: () -> Void
    public let onClose: () -> Void

    public init(
        machines: [FleetMachineSummary],
        selectedEnvironmentId: String?,
        hubEnvironmentId: String? = nil,
        pinnedIds: [String],
        recentIds: [String],
        allowAllOption: Bool = false,
        preserveOrder: Bool = false,
        initialState: FleetSwitcherSheetState = FleetSwitcherSheetState(),
        onSelectMachine: @escaping (String?) -> Void,
        onSetHub: ((String) -> Void)? = nil,
        onTogglePin: ((String) -> Void)? = nil,
        onPairMachine: @escaping () -> Void,
        onClose: @escaping () -> Void = {}
    ) {
        self.machines = machines
        self.selectedEnvironmentId = selectedEnvironmentId
        self.hubEnvironmentId = hubEnvironmentId
        self.pinnedIds = pinnedIds
        self.recentIds = recentIds
        self.allowAllOption = allowAllOption
        self.preserveOrder = preserveOrder
        self._sheetState = State(initialValue: initialState)
        self.onSelectMachine = onSelectMachine
        self.onSetHub = onSetHub
        self.onTogglePin = onTogglePin
        self.onPairMachine = onPairMachine
        self.onClose = onClose
    }

    private var counts: FleetCounts { FleetModel.counts(machines) }

    /// Shown only when the caller can promote a hub (Settings › Machines passes `onSetHub`).
    var hubPrompt: FleetHubPrompt? {
        guard onSetHub != nil,
              let pair = FleetModel.offlineHubStandby(machines: machines, hubEnvironmentId: hubEnvironmentId) else { return nil }
        return FleetHubPrompt(hub: pair.hub, standby: pair.standby)
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                FleetSwitcherHeaderSection(
                    hubPrompt: hubPrompt,
                    counts: counts,
                    sheetState: $sheetState,
                    onPromote: { pendingHubPrompt = hubPrompt }
                )
                ScrollView {
                    FleetSwitcherListSection(
                        machines: machines,
                        items: items,
                        selectedEnvironmentId: selectedEnvironmentId,
                        hubEnvironmentId: hubEnvironmentId,
                        onSelect: select,
                        onTogglePin: onTogglePin
                    )
                    .padding(.bottom, 16)
                }
                .scrollDismissesKeyboard(.interactively)
                FleetSwitcherFooter(onPair: pair)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .principal) {
                    FleetSwitcherTitle(counts: counts)
                }
                ToolbarItem(placement: .primaryAction) {
                    Button(action: close) {
                        Image(systemName: "xmark")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel("Close")
                }
            }
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .onDisappear {
            sheetState.reset()
            onClose()
        }
        .alert(
            pendingHubPrompt?.alertTitle ?? "",
            isPresented: Binding(get: { pendingHubPrompt != nil }, set: { if !$0 { pendingHubPrompt = nil } }),
            presenting: pendingHubPrompt
        ) { prompt in
            Button(FleetHubPrompt.cancelTitle, role: .cancel) {}
            Button(FleetHubPrompt.confirmTitle) { onSetHub?(prompt.standby.environmentId) }
        } message: { prompt in
            Text(prompt.alertMessage)
        }
    }

    private var items: [FleetSwitcherListItem] {
        FleetModel.listItems(
            machines,
            query: sheetState.query,
            filter: sheetState.filter,
            pinnedIds: pinnedIds,
            recentIds: recentIds,
            includeAllOption: allowAllOption,
            preserveOrder: preserveOrder
        )
    }

    private func close() {
        sheetState.reset()
        dismiss()
    }

    private func select(_ environmentId: String?) {
        onSelectMachine(environmentId)
        close()
    }

    private func pair() {
        close()
        onPairMachine()
    }
}

struct FleetSwitcherTitle: View {
    @Environment(\.goatPalette) private var palette
    let counts: FleetCounts

    var body: some View {
        HStack(spacing: 8) {
            Text("Machines")
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            Text("\(counts.online)/\(counts.total)")
                .font(.caption)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// Banner, search field and health chips above the list.
struct FleetSwitcherHeaderSection: View {
    let hubPrompt: FleetHubPrompt?
    let counts: FleetCounts
    @Binding var sheetState: FleetSwitcherSheetState
    let onPromote: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            if let hubPrompt {
                FleetOfflineHubBanner(prompt: hubPrompt, onPromote: onPromote)
            }
            GoatSearchField("Search machines", text: $sheetState.query)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .accessibilityLabel("Search machines")
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 8)
            GoatHorizontalChipStrip(spacing: 8) {
                ForEach(FleetHealthFilter.allCases) { filter in
                    GoatFilterChip(
                        FleetRowCopy.filterTitle(filter),
                        count: FleetRowCopy.filterCount(filter, counts: counts),
                        isSelected: sheetState.filter == filter
                    ) {
                        sheetState.filter = filter
                    }
                }
            }
            .padding(.bottom, 4)
        }
    }
}

/// The rows, or the empty state when nothing matches.
struct FleetSwitcherListSection: View {
    @Environment(\.goatPalette) private var palette
    let machines: [FleetMachineSummary]
    let items: [FleetSwitcherListItem]
    let selectedEnvironmentId: String?
    let hubEnvironmentId: String?
    let onSelect: (String?) -> Void
    let onTogglePin: ((String) -> Void)?

    var body: some View {
        if items.isEmpty {
            emptyState
        } else {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(items) { item in
                    row(item)
                }
            }
        }
    }

    @ViewBuilder
    private func row(_ item: FleetSwitcherListItem) -> some View {
        switch item {
        case .section(let kind, let count):
            FleetSectionHeaderRow(section: kind, count: count)
        case .allMachines(let total, let online):
            FleetAllMachinesRow(total: total, online: online, isSelected: selectedEnvironmentId == nil) {
                onSelect(nil)
            }
        case .machine(let machine, let pinned, _, _):
            FleetMachineRow(
                machine: machine,
                isPinned: pinned,
                isSelected: selectedEnvironmentId == machine.environmentId,
                isHub: machines.count >= 2 && hubEnvironmentId == machine.environmentId,
                onSelect: { onSelect(machine.environmentId) },
                onTogglePin: onTogglePin.map { toggle in { toggle(machine.environmentId) } }
            )
        }
    }

    private var emptyState: some View {
        VStack(spacing: 4) {
            Text(machines.isEmpty ? "No machines paired yet" : "No matching machines")
                .font(.callout.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(machines.isEmpty
                 ? "Pair your desktop with a QR code to control bots and threads from here."
                 : "Try a different search term or health filter.")
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 32)
        .padding(.vertical, 48)
        .frame(maxWidth: .infinity)
    }
}

struct FleetSwitcherFooter: View {
    @Environment(\.goatPalette) private var palette
    let onPair: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            GoatPrimaryButton("Pair machine", systemImage: "plus", isFullWidth: true, action: onPair)
                .accessibilityLabel("Pair machine")
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 8)
        }
        .background(palette.sheet.color)
    }
}
