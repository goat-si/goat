import SwiftUI

/// A second button of a tab header, left of the trailing one.
public struct WorkspaceTabHeaderAction {
    public let symbol: String
    public let accessibilityLabel: String
    public let action: () -> Void

    public init(symbol: String, accessibilityLabel: String, action: @escaping () -> Void) {
        self.symbol = symbol
        self.accessibilityLabel = accessibilityLabel
        self.action = action
    }
}

/// Shared `52pt` top header across Bots, Threads, Inbox, and Library tabs so tab switches never shift chrome.
/// Mirrors `apps/mobile/src/features/workspace/WorkspaceTabHeader.tsx:21-91` 1:1 (zero full-width bottom divider)
/// while preserving the single-generic `WorkspaceTabHeader<CenterContent>` public API signature.
public struct WorkspaceTabHeader<CenterContent: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let accountInitials: String
    public let trailingSymbol: String
    public let trailingAccessibilityLabel: String
    public let onAccountTap: () -> Void
    public let onTrailingTap: () -> Void
    /// False hides the trailing button and keeps its slot, so the centre stays centred (a tab hides an action whose
    /// destination is not registered).
    public let trailingVisible: Bool
    public let secondaryAction: WorkspaceTabHeaderAction?
    @ViewBuilder public let center: () -> CenterContent

    public init(
        accountInitials: String,
        trailingSymbol: String,
        trailingAccessibilityLabel: String,
        trailingVisible: Bool = true,
        secondaryAction: WorkspaceTabHeaderAction? = nil,
        onAccountTap: @escaping () -> Void,
        onTrailingTap: @escaping () -> Void,
        @ViewBuilder center: @escaping () -> CenterContent
    ) {
        self.accountInitials = accountInitials
        self.trailingSymbol = trailingSymbol
        self.trailingAccessibilityLabel = trailingAccessibilityLabel
        self.trailingVisible = trailingVisible
        self.secondaryAction = secondaryAction
        self.onAccountTap = onAccountTap
        self.onTrailingTap = onTrailingTap
        self.center = center
    }

    public var body: some View {
        HStack(spacing: 8) {
            Button(action: onAccountTap) {
                ZStack(alignment: .leading) {
                    Text(accountInitials)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(width: 38, height: 38)
                        .background(palette.primary.color)
                        .clipShape(Circle())
                }
                .frame(
                    width: GoatTokens.Layout.minTouchTarget,
                    height: GoatTokens.Layout.minTouchTarget,
                    alignment: .leading
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(
                GoatL10n.string(
                    .actionOpenAccount,
                    locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                )
            )

            center()
                .frame(maxWidth: .infinity, alignment: .center)

            // The circles are 6 pt narrower than their touch areas, which is the gap between the two.
            HStack(spacing: 0) {
                if let secondaryAction {
                    circleButton(secondaryAction.symbol, label: secondaryAction.accessibilityLabel, action: secondaryAction.action)
                }
                if trailingVisible {
                    circleButton(trailingSymbol, label: trailingAccessibilityLabel, action: onTrailingTap)
                } else {
                    Color.clear
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .accessibilityHidden(true)
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    private func circleButton(_ symbol: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            ZStack(alignment: .trailing) {
                Image(systemName: symbol)
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(
                        width: GoatTokens.Layout.headerActionButtonSize,
                        height: GoatTokens.Layout.headerActionButtonSize
                    )
                    // RN `WorkspaceTabHeaderButton` sits on `GlassSurface`.
                    .workspaceFloatingGlass(palette, in: Circle(), interactive: true)
            }
            .frame(
                width: GoatTokens.Layout.minTouchTarget,
                height: GoatTokens.Layout.minTouchTarget,
                alignment: .trailing
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

/// RN `ThreadsTabTitle` (`ThreadsTabHeader.tsx:21-33`, `CompactBrandTitle.tsx:21-75`,
/// `WorkspaceConnectionTitle.tsx:193-233`): the `CompactBrandTitle` wordmark (`GoatWordmark` 15pt + `"GOAT"`
/// 18pt bold `+0.72` tracking + optional `DEV` channel pill) with a quiet status pill beside it only while
/// the connection is not healthy. Only the status pill is a button; it opens Environments.
public struct WorkspaceCompactBrandTitle: View {
    @Environment(\.goatPalette) private var palette
    public let connectionSubtitle: String?
    public let isDegraded: Bool
    public let penChannel: GoatPenChannel?
    public let onStatusTap: (() -> Void)?

    public init(
        connectionSubtitle: String? = nil,
        isDegraded: Bool = false,
        penChannel: GoatPenChannel? = nil,
        onStatusTap: (() -> Void)? = nil
    ) {
        self.connectionSubtitle = connectionSubtitle
        self.isDegraded = isDegraded
        self.penChannel = penChannel
        self.onStatusTap = onStatusTap
    }

    public var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                GoatWordmarkView(height: 15, color: palette.foreground.color)
                Text("GOAT")
                    .font(.system(size: 18, weight: .bold))
                    .tracking(0.72)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                if let penChannel {
                    GoatBrandChannelPill(channel: penChannel)
                }
            }
            .fixedSize()
            .accessibilityElement(children: .combine)
            .accessibilityLabel("GOAT, Threads")
            // The pill is a button to Environments; it shows only once that screen is registered, so it is never
            // drawn as a dead control.
            if let connectionSubtitle, !connectionSubtitle.isEmpty, let onStatusTap {
                Button {
                    onStatusTap()
                } label: {
                    HStack(spacing: 6) {
                        if isDegraded {
                            Image(systemName: "wifi.slash")
                                .font(.system(size: 12))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        Text(connectionSubtitle)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 2)
                    .background(palette.groupedCard.color, in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(connectionSubtitle)
                .accessibilityHint("Opens environment settings")
                .transition(.opacity)
            }
        }
    }
}

/// Exact RN `WorkspaceSearchField` (`height: 48`, `cornerRadius: 24`, pill surface directly below the `52pt` header).
public struct WorkspaceSearchField: View {
    @Environment(\.goatPalette) private var palette
    public let placeholder: String
    @Binding public var text: String
    /// RN `autoFocus`: the Threads field focuses as it opens (`ThreadsTabHeader.tsx:102-106`).
    public let autoFocus: Bool
    /// What the clear button does after it emptied the field. Nil keeps the keyboard for the next words.
    public let onClear: (() -> Void)?
    @FocusState private var isFocused: Bool

    public init(_ placeholder: String, text: Binding<String>, autoFocus: Bool = false, onClear: (() -> Void)? = nil) {
        self.placeholder = placeholder
        self._text = text
        self.autoFocus = autoFocus
        self.onClear = onClear
    }

    public var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            TextField(placeholder, text: $text)
                .font(.system(size: 16, weight: .regular))
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .focused($isFocused)
                // RN `returnKeyType="search"` + `onSubmitEditing={Keyboard.dismiss}` (`WorkspaceSearchField.tsx:52-55`).
                .submitLabel(.search)
                .onSubmit { isFocused = false }
                .accessibilityLabel(placeholder)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                #endif
            if !text.isEmpty {
                Button {
                    // RN clears and keeps the keyboard (`ThreadsTabHeader.tsx:109-112`).
                    text = ""
                    if let onClear { onClear() } else { isFocused = true }
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 18))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(
                            width: GoatTokens.Layout.minTouchTarget,
                            height: GoatTokens.Layout.minTouchTarget
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, text.isEmpty ? 16 : 4)
        .frame(height: 48)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 24, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 8)
        // `.task` runs after the field is in the hierarchy, so the first focus request is not dropped.
        .task {
            if autoFocus { isFocused = true }
        }
    }
}

/// Exact RN `MachinePill` (`<Name> · <online>/<total>` with 8pt dot, 14pt laptop/server icon, 11pt chevron).
public struct WorkspaceMachinePill: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let machine: MachineSummary?
    public let machines: [MachineSummary]
    public let selectedMachineName: String?
    public let needsYouCount: Int
    public let isActive: Bool
    public let onTap: () -> Void

    public init(
        machine: MachineSummary?,
        machines: [MachineSummary] = [],
        selectedMachineName: String? = nil,
        needsYouCount: Int = 0,
        isActive: Bool = false,
        onTap: @escaping () -> Void
    ) {
        self.machine = machine
        self.machines = machines
        self.selectedMachineName = selectedMachineName
        self.needsYouCount = needsYouCount
        self.isActive = isActive
        self.onTap = onTap
    }

    private var totalCount: Int {
        if !machines.isEmpty {
            return machines.count
        }
        return machine == nil ? 0 : 1
    }

    private var onlineCount: Int {
        if !machines.isEmpty {
            return machines.onlineCount
        }
        return machine?.status.countsAsOnline == true ? 1 : 0
    }

    var displayLabel: String {
        displayLabel(locale: GoatL10n.activeLocale)
    }

    func displayLabel(locale: Locale) -> String {
        guard totalCount > 0 else { return GoatL10n.string(.actionPairMachine, locale: locale) }
        let baseName = selectedMachineName ?? machine?.name ?? GoatL10n.string(.machinesAll, locale: locale)
        return "\(baseName) · \(onlineCount)/\(totalCount)"
    }

    private var deviceSymbol: String {
        if totalCount > 1 && selectedMachineName == nil && machine == nil {
            return "server.rack"
        }
        return "laptopcomputer"
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onTap) {
            RNCompactChip(
                label: displayLabel(locale: effectiveLocale),
                isSelected: isActive,
                trailingSymbol: "chevron.down",
                isGlass: true
            ) {
                HStack(spacing: 6) {
                    Circle()
                        .fill(statusColor)
                        .frame(width: 8, height: 8)
                        .accessibilityHidden(true)
                    Image(systemName: deviceSymbol)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(isActive ? palette.primaryForeground.color : palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel(locale: effectiveLocale))
        .accessibilityHint("Opens host switcher")
    }

    var accessibilityLabel: String {
        accessibilityLabel(locale: GoatL10n.activeLocale)
    }

    func accessibilityLabel(locale: Locale) -> String {
        guard totalCount > 0 else { return GoatL10n.string(.actionPairMachine, locale: locale) }
        let baseName = selectedMachineName ?? machine?.name ?? GoatL10n.string(.machinesAll, locale: locale)
        if GoatL10n.isKoreanLocale(locale) {
            return "\(baseName), \(onlineCount)/\(totalCount) \(GoatL10n.string(.commonOnline, locale: locale))"
        }
        return "\(baseName), \(onlineCount) of \(totalCount) online"
    }

    enum Dot: Equatable { case muted, attention, online }

    /// RN `MachinePill.tsx:30-36`: attention while a machine needs you, else online when any machine is online,
    /// else muted. A selected single machine follows the same rule through its 0/1 count.
    var dot: Dot {
        guard totalCount > 0 else { return .muted }
        if needsYouCount > 0 { return .attention }
        return onlineCount > 0 ? .online : .muted
    }

    private var statusColor: Color {
        switch dot {
        case .muted: palette.iconMuted.color
        case .attention: palette.attention.color
        case .online: palette.statusOnline.color
        }
    }
}

public extension MachineConnectionStatus {
    /// RN counts a paired host as online when its connection state is `connected`
    /// (`use-fleet-machine-counts.ts:122`, `fleetModel.ts:81-83` and `:141`). RN has no per-machine degraded state:
    /// native `.degraded` is a working connection on a slower route, so it counts as online, as Settings > Machines
    /// does (`SettingsMachineModels.swift:25`).
    var countsAsOnline: Bool { self == .online || self == .degraded }
}

public extension Collection where Element == MachineSummary {
    /// The `online` of RN's `<online>/<total>` machine counts.
    var onlineCount: Int { filter { $0.status.countsAsOnline }.count }
}
