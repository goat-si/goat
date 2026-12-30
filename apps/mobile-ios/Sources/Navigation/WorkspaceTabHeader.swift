import SwiftUI

/// One more button in a tab header, left of the trailing one.
public struct WorkspaceTabHeaderAction: Identifiable {
    public enum Glyph: Equatable, Sendable { case symbol(String), plug }
    public let id: String
    public let glyph: Glyph
    public let accessibilityLabel: String
    /// Read after the label when the button carries a dot.
    public let accessibilityValue: String
    public let showsDot: Bool
    public let action: () -> Void

    public init(
        id: String, glyph: Glyph, accessibilityLabel: String, accessibilityValue: String = "", showsDot: Bool = false,
        action: @escaping () -> Void
    ) {
        self.id = id
        self.glyph = glyph
        self.accessibilityLabel = accessibilityLabel
        self.accessibilityValue = accessibilityValue
        self.showsDot = showsDot
        self.action = action
    }
}

/// Pure width threshold for folding extra tab-header actions (Search + Connect Apps) into `...`
/// inside a narrow split-view sidebar (< 320pt, matching Android's <= 315dp Bots header rule).
public enum WorkspaceTabHeaderLayout {
    public static let foldThresholdWidth: CGFloat = 320

    public static func foldsExtraActions(
        containerWidth: CGFloat,
        extraActionCount: Int,
        allowFolding: Bool = true
    ) -> Bool {
        allowFolding && extraActionCount >= 2 && containerWidth > 0 && containerWidth < foldThresholdWidth
    }
}

/// Shared `52pt` top header across Bots, Threads, Inbox, and Library tabs so tab switches never shift chrome.
/// Mirrors `apps/mobile/src/features/workspace/WorkspaceTabHeader.tsx:21-91` 1:1 (zero full-width bottom divider)
/// while preserving the single-generic `WorkspaceTabHeader<CenterContent>` public API signature.
public struct WorkspaceTabHeader<CenterContent: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var measuredWidth: CGFloat = 0

    public let accountInitials: String
    public let trailingSymbol: String
    public let trailingAccessibilityLabel: String
    public let onAccountTap: () -> Void
    public let onTrailingTap: () -> Void
    /// False hides the trailing button and keeps its slot, so the centre stays centred (a tab hides an action whose
    /// destination is not registered).
    public let trailingVisible: Bool
    /// More buttons before the trailing one. They sit closer together, so three still leave room for the centre.
    public let extraActions: [WorkspaceTabHeaderAction]
    /// False keeps actions unfolded (e.g. while inline search is open so Cancel stays directly tappable).
    public let allowExtraActionFolding: Bool
    public let centerAlignment: Alignment
    @ViewBuilder public let center: () -> CenterContent

    public init(
        accountInitials: String,
        trailingSymbol: String,
        trailingAccessibilityLabel: String,
        trailingVisible: Bool = true,
        extraActions: [WorkspaceTabHeaderAction] = [],
        allowExtraActionFolding: Bool = true,
        centerAlignment: Alignment = .center,
        onAccountTap: @escaping () -> Void,
        onTrailingTap: @escaping () -> Void,
        @ViewBuilder center: @escaping () -> CenterContent
    ) {
        self.accountInitials = accountInitials
        self.trailingSymbol = trailingSymbol
        self.trailingAccessibilityLabel = trailingAccessibilityLabel
        self.trailingVisible = trailingVisible
        self.extraActions = extraActions
        self.allowExtraActionFolding = allowExtraActionFolding
        self.centerAlignment = centerAlignment
        self.onAccountTap = onAccountTap
        self.onTrailingTap = onTrailingTap
        self.center = center
    }

    public var body: some View {
        let foldExtraActions = WorkspaceTabHeaderLayout.foldsExtraActions(
            containerWidth: measuredWidth,
            extraActionCount: extraActions.count,
            allowFolding: allowExtraActionFolding
        )
        headerRow(foldExtraActions: foldExtraActions)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
            .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { width in
                if abs(measuredWidth - width) > 0.5 {
                    measuredWidth = width
                }
            }
    }

    private func headerRow(foldExtraActions: Bool) -> some View {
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
                .frame(maxWidth: .infinity, alignment: centerAlignment)

            HStack(spacing: 0) {
            if foldExtraActions {
                let anyDot = extraActions.contains(where: \.showsDot)
                let attentionValues = extraActions.map(\.accessibilityValue).filter { !$0.isEmpty }.joined(separator: ", ")
                Menu {
                    ForEach(extraActions) { item in
                        Button(action: item.action) {
                            Text(item.accessibilityLabel)
                        }
                        .accessibilityLabel(item.accessibilityLabel)
                        .accessibilityValue(item.accessibilityValue)
                    }
                } label: {
                    circle { glyph(.symbol("ellipsis")) }
                        .overlay(alignment: .topTrailing) {
                            if anyDot {
                                Circle()
                                    .fill(palette.attention.color)
                                    .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                                    .padding(1.5)
                                    .background(palette.screen.color, in: Circle())
                            }
                        }
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("More actions", ko: "더 보기", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .accessibilityValue(attentionValues)
            } else {
            ForEach(extraActions) { item in
                Button(action: item.action) {
                    circle { glyph(item.glyph) }
                        .overlay(alignment: .topTrailing) {
                            if item.showsDot {
                                Circle()
                                    .fill(palette.attention.color)
                                    .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                                    .padding(1.5)
                                    .background(palette.screen.color, in: Circle())
                            }
                        }
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(item.accessibilityLabel)
                .accessibilityValue(item.accessibilityValue)
            }
            }
            if trailingVisible {
            Button(action: onTrailingTap) {
                ZStack(alignment: .trailing) {
                    circle { glyph(.symbol(trailingSymbol)) }
                }
                .frame(
                    width: GoatTokens.Layout.minTouchTarget,
                    height: GoatTokens.Layout.minTouchTarget,
                    alignment: .trailing
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(trailingAccessibilityLabel)
            } else {
                Color.clear
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .accessibilityHidden(true)
            }
            }
        }
    }

    /// RN `WorkspaceTabHeaderButton` sits on `GlassSurface`.
    private func circle(@ViewBuilder _ content: () -> some View) -> some View {
        content()
            .foregroundStyle(palette.icon.color)
            .frame(width: GoatTokens.Layout.headerActionButtonSize, height: GoatTokens.Layout.headerActionButtonSize)
            .workspaceFloatingGlass(palette, in: Circle(), interactive: true)
    }

    @ViewBuilder
    private func glyph(_ glyph: WorkspaceTabHeaderAction.Glyph) -> some View {
        switch glyph {
        case .symbol(let name): Image(systemName: name).font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
        case .plug: ConnectAppsPlugGlyph(size: GoatTokens.Layout.headerIconSize + 2)
        }
    }
}

/// RN `ThreadsTabTitle` (`ThreadsTabHeader.tsx:21-33`, `CompactBrandTitle.tsx:21-75`,
/// `WorkspaceConnectionTitle.tsx:193-233`): the `CompactBrandTitle` wordmark (`GoatWordmark` 15pt + `"GOAT"`
/// 18pt bold `+0.72` tracking + optional `DEV` channel pill) with a quiet status pill beside it only while
/// the connection is not healthy. Only the status pill is a button; it opens Environments.
public struct WorkspaceCompactBrandTitle: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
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
            .accessibilityLabel("GOAT, " + GoatL10n.string(.tabThreads, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
                .accessibilityHint(GoatL10n.sourceText("Opens environment settings"))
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
                .accessibilityLabel(GoatL10n.sourceText("Clear search"))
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
    /// Two machines can share a name, so the compact style finds the picked one by id.
    public let selectedMachineID: String?
    public let needsYouCount: Int
    public let isActive: Bool
    public let style: Style
    public let onTap: () -> Void

    /// `compact` is the Bots header: the count alone for all machines, the short name alone for one.
    public enum Style: Sendable { case full, compact }

    public init(
        machine: MachineSummary?,
        machines: [MachineSummary] = [],
        selectedMachineName: String? = nil,
        selectedMachineID: String? = nil,
        needsYouCount: Int = 0,
        isActive: Bool = false,
        style: Style = .full,
        onTap: @escaping () -> Void
    ) {
        self.style = style
        self.machine = machine
        self.machines = machines
        self.selectedMachineName = selectedMachineName
        self.selectedMachineID = selectedMachineID
        self.needsYouCount = needsYouCount
        self.isActive = isActive
        self.onTap = onTap
    }

    private var pickedMachine: MachineSummary? {
        machines.first { selectedMachineID == nil ? $0.name == selectedMachineName : $0.id == selectedMachineID }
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
        if style == .compact {
            guard let name = selectedMachineName else { return "\(onlineCount)/\(totalCount)" }
            return Self.shortName(name, among: machines.map(\.name))
        }
        let baseName = selectedMachineName ?? machine?.name ?? GoatL10n.string(.machinesAll, locale: locale)
        return "\(baseName) · \(onlineCount)/\(totalCount)"
    }

    /// "Minji's MacBook Pro" as "MacBook Pro", unless another machine would then read the same.
    static func shortName(_ name: String, among names: [String]) -> String {
        func short(_ name: String) -> String {
            var text = name.trimmingCharacters(in: .whitespacesAndNewlines)
            if text.lowercased().hasSuffix(".local") { text.removeLast(6) }
            for mark in ["’s ", "'s ", "의 "] {
                if let range = text.range(of: mark), range.lowerBound != text.startIndex, range.upperBound != text.endIndex {
                    return String(text[range.upperBound...])
                }
            }
            return text
        }
        let result = short(name)
        return names.filter { short($0).caseInsensitiveCompare(result) == .orderedSame }.count > 1 ? name : result
    }

    private var deviceSymbol: String {
        if totalCount > 1 && selectedMachineName == nil && machine == nil {
            return "server.rack"
        }
        return "laptopcomputer"
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if style == .compact {
            compactBody(effectiveLocale)
        } else {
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
            .frame(maxWidth: 210)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel(locale: effectiveLocale))
        .accessibilityHint(GoatL10n.sourceText("Opens host switcher"))
        }
    }

    /// Dot, count or name, chevron. It grows with the text size up to the largest standard one, as bars do, and long
    /// names lose their end.
    private func compactBody(_ locale: Locale) -> some View {
        Button(action: onTap) {
            HStack(spacing: 6) {
                Circle().fill(statusColor).frame(width: 8, height: 8)
                Text(displayLabel(locale: locale))
                    .goatScaledFont(size: 14, weight: .semibold)
                    .monospacedDigit()
                    .lineLimit(1)
                    .truncationMode(.tail)
                    // A count stays whole. A name may lose its end.
                    .minimumScaleFactor(selectedMachineName == nil ? 0.6 : 1)
                    .foregroundStyle(isActive ? palette.primaryForeground.color : palette.foreground.color)
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(isActive ? palette.primaryForeground.color : palette.iconMuted.color)
            }
            .padding(.horizontal, 12)
            .frame(maxWidth: 168)
            .frame(minHeight: GoatTokens.Layout.headerActionButtonSize)
            .modifier(CompactMachinePillSurface(isActive: isActive))
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .accessibilityLabel(accessibilityLabel(locale: locale))
        .accessibilityHint(GoatL10n.sourceText("Opens host switcher"))
        .accessibilityShowsLargeContentViewer { Text(accessibilityLabel(locale: locale)) }
    }

    var accessibilityLabel: String {
        accessibilityLabel(locale: GoatL10n.activeLocale)
    }

    func accessibilityLabel(locale: Locale) -> String {
        guard totalCount > 0 else { return GoatL10n.string(.actionPairMachine, locale: locale) }
        let baseName = selectedMachineName ?? machine?.name ?? GoatL10n.string(.machinesAll, locale: locale)
        if style == .compact {
            // One picked machine is on or off. A count would be about the others.
            if let picked = pickedMachine {
                return (picked.status.countsAsOnline ? ConnectAppsText.machineConnected : .machineDisconnected).format(locale, picked.name)
            }
            return ConnectAppsText.machinesConnected.format(locale, baseName, onlineCount, totalCount)
        }
        return GoatL10n.sourceText("\(baseName), \(onlineCount) of \(totalCount) online", locale: locale)
    }

    enum Dot: Equatable { case muted, attention, online }

    /// RN `MachinePill.tsx:30-36`: attention while a machine needs you, else online when any machine is online,
    /// else muted. A selected single machine follows the same rule through its 0/1 count.
    var dot: Dot {
        guard totalCount > 0 else { return .muted }
        if needsYouCount > 0 { return .attention }
        if style == .compact, let picked = pickedMachine {
            return picked.status.countsAsOnline ? .online : .muted
        }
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

private struct CompactMachinePillSurface: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let isActive: Bool
    func body(content: Content) -> some View {
        if isActive {
            content.background(palette.primary.color, in: Capsule())
        } else {
            content.workspaceFloatingGlass(palette, in: Capsule(), interactive: true)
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
