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
        VStack(spacing: 0) {
            FleetSwitcherTopBar(counts: counts, onClose: close)
            FleetSwitcherHeaderSection(
                hubPrompt: hubPrompt,
                counts: counts,
                sheetState: $sheetState,
                onPromote: { pendingHubPrompt = hubPrompt }
            )
            if items.isEmpty {
                FleetSwitcherEmptyState(hasMachines: !machines.isEmpty)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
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
            }
            FleetSwitcherFooter(onPair: pair)
        }
        .background(palette.sheet.color.ignoresSafeArea())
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

/// Left-aligned RN sheet header ("Machines 1/1") with circular close button and hairline divider
/// (`FleetSwitcherSheet.tsx:322-344`).
struct FleetSwitcherTopBar: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    let counts: FleetCounts
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .center, spacing: 8) {
                FleetSwitcherTitle(counts: counts)
                Spacer(minLength: 8)
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .background(RNWorkspaceSurfaces.cardAlt(for: palette), in: Circle())
                        .overlay(
                            Circle()
                                .strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                        .contentShape(Circle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(localized("Close"))
            }
            .padding(.horizontal, 16)
            .padding(.top, 18)
            .padding(.bottom, 12)

            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }
}

struct FleetSwitcherTitle: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let counts: FleetCounts

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(GoatL10n.string(.machinesTitle, locale: effectiveLocale))
                .font(.system(size: 20, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
            Text("\(counts.online)/\(counts.total)")
                .font(.system(size: 13))
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// Banner, search field and health chips above the list (`FleetSwitcherSheet.tsx:346-445`).
struct FleetSwitcherHeaderSection: View {
    @Environment(\.goatPalette) private var palette
    let hubPrompt: FleetHubPrompt?
    let counts: FleetCounts
    @Binding var sheetState: FleetSwitcherSheetState
    let onPromote: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            if let hubPrompt {
                FleetOfflineHubBanner(prompt: hubPrompt, onPromote: onPromote)
            }
            FleetSwitcherSearchField(text: $sheetState.query)
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 10)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(FleetHealthFilter.allCases) { filter in
                        FleetSwitcherFilterChip(
                            title: FleetRowCopy.filterTitle(filter),
                            count: FleetRowCopy.filterCount(filter, counts: counts),
                            isSelected: sheetState.filter == filter
                        ) {
                            sheetState.filter = filter
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 10)
            }
        }
    }
}

/// RN rounded-2xl search bar (`FleetSwitcherSheet.tsx:375-410`).
struct FleetSwitcherSearchField: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @FocusState private var isFocused: Bool
    @Binding var text: String

    var body: some View {
        let inputFill = RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.sheet.color
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 15, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
            TextField(
                TerminalL10n.string(.searchMachines),
                text: $text,
                prompt: Text(TerminalL10n.string(.searchMachines)).foregroundStyle(palette.iconMuted.color)
            )
            .font(.system(size: 14))
            .foregroundStyle(palette.foreground.color)
            .textFieldStyle(.plain)
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .focused($isFocused)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .accessibilityLabel(TerminalL10n.string(.searchMachines))
            if !text.isEmpty {
                Button {
                    text = ""
                    isFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 16))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Circle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(localized("Clear search"))
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, text.isEmpty ? 12 : 2)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(inputFill))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .onTapGesture { isFocused = true }
    }
}

/// RN neutral health filter pill (`FleetSwitcherSheet.tsx:417-445`): solid ink when selected,
/// crisp white card with 1px border and muted tabular count when unselected.
struct FleetSwitcherFilterChip: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let count: Int
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Text(title)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                    .lineLimit(1)
                Text("\(count)")
                    .font(.system(size: 13))
                    .monospacedDigit()
                    .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(
                Capsule(style: .continuous)
                    .fill(isSelected ? palette.primary.color : RNWorkspaceSurfaces.cardAlt(for: palette))
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        isSelected ? Color.clear : palette.border.color,
                        lineWidth: isSelected ? 0 : GoatTokens.Layout.borderWidth
                    )
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel("\(title) \(count)")
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

struct FleetSwitcherEmptyState: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    let hasMachines: Bool

    var body: some View {
        VStack(spacing: 4) {
            Text(hasMachines ? localized("No matching machines") : localized("No machines paired yet"))
                .font(.callout.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(hasMachines
                 ? localized("Try a different search term or health filter.")
                 : localized("Pair your desktop with a QR code to control bots and threads from here."))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 32)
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
        FleetSwitcherEmptyState(hasMachines: !machines.isEmpty)
            .padding(.vertical, 48)
            .frame(maxWidth: .infinity)
    }
}

struct FleetSwitcherFooter: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let onPair: () -> Void

    var body: some View {
        let pairLabel = GoatL10n.string(.actionPairMachine, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        VStack(spacing: 0) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            GoatPrimaryButton(pairLabel, systemImage: "plus", isFullWidth: true, action: onPair)
                .accessibilityLabel(pairLabel)
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 8)
        }
        .background(palette.sheet.color)
    }
}
