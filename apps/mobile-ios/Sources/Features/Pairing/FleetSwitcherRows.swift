import SwiftUI

/// Copy and colors of one machine row (FleetSwitcherSheet.tsx:42-73,184-199).
public enum FleetRowCopy {
    public static func statusLabel(_ status: FleetMachineStatus) -> String {
        switch status {
        case .online: return "Online"
        case .connecting: return "Connecting"
        case .sleeping: return "Sleeping"
        case .offline: return "Offline"
        case .switchedOff: return "Switched off"
        case .error: return "Error"
        }
    }

    public static func metaLabel(_ machine: FleetMachineSummary) -> String {
        if machine.waitingCount > 0 {
            return "Needs you · \(machine.waitingCount)"
        }
        if machine.runningCount > 0 {
            return "\(statusLabel(machine.status)) · \(machine.runningCount) working"
        }
        return statusLabel(machine.status)
    }

    public static func sectionTitle(_ section: FleetSwitcherSectionKind) -> String {
        switch section {
        case .pinned: return "Pinned"
        case .recent: return "Recent"
        case .all: return "All machines"
        }
    }

    public static func filterTitle(_ filter: FleetHealthFilter) -> String {
        switch filter {
        case .all: return "All"
        case .needsYou: return "Needs you"
        case .online: return "Online"
        case .offline: return "Offline"
        }
    }

    public static func filterCount(_ filter: FleetHealthFilter, counts: FleetCounts) -> Int {
        switch filter {
        case .all: return counts.total
        case .needsYou: return counts.needsYou
        case .online: return counts.online
        case .offline: return counts.offline
        }
    }

    static func dotColor(_ machine: FleetMachineSummary, palette: GoatColorPalette) -> Color {
        if machine.waitingCount > 0 { return palette.attention.color }
        switch machine.status {
        case .online: return palette.statusOnline.color
        case .connecting: return palette.attention.color
        case .error: return palette.danger.color
        case .sleeping, .offline, .switchedOff: return palette.iconMuted.color
        }
    }

    static func metaColor(_ machine: FleetMachineSummary, palette: GoatColorPalette) -> Color {
        if machine.waitingCount > 0 { return palette.attention.color }
        if machine.status == .error { return palette.danger.color }
        return palette.foregroundMuted.color
    }
}

/// Offline-hub banner and its "Set as Hub" confirmation (FleetSwitcherSheet.tsx:273-302,345-372).
public struct FleetHubPrompt: Sendable, Equatable {
    public let hub: FleetMachineSummary
    public let standby: FleetMachineSummary

    public var bannerTitle: String { "Hub (\(hub.label)) is offline" }
    public var bannerBody: String { "Switch to \(standby.label) now or promote it as your primary Hub." }
    public var buttonTitle: String { "Set \(standby.label) as Hub" }
    public var alertTitle: String { "Set \(standby.label) as Hub?" }
    public static let cancelTitle = "Cancel"
    public static let confirmTitle = "Set as Hub"

    public var alertMessage: String {
        let base = "Make \(standby.label) your primary Hub? \(hub.label) stays saved on this phone and will reconnect automatically when it returns."
        guard MachineFormFactor.isSleepProne(standby.label) else { return base }
        return base + "\n\nLaptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server."
    }
}

struct FleetSectionHeaderRow: View {
    @Environment(\.goatPalette) private var palette
    let section: FleetSwitcherSectionKind
    let count: Int

    var body: some View {
        HStack {
            Text(FleetRowCopy.sectionTitle(section))
                .font(.caption.weight(.medium))
            Spacer()
            Text("\(count)")
                .font(.caption)
                .monospacedDigit()
        }
        .foregroundStyle(palette.foregroundMuted.color)
        .padding(.horizontal, 16)
        .padding(.top, 16)
        .padding(.bottom, 6)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

struct FleetAllMachinesRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let total: Int
    let online: Int
    let isSelected: Bool
    let onSelect: () -> Void

    var body: some View {
        let allMachinesLabel = GoatL10n.string(.machinesAll, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Button(action: onSelect) {
            HStack(spacing: 12) {
                Circle().fill(palette.statusOnline.color).frame(width: 10, height: 10)
                VStack(alignment: .leading, spacing: 2) {
                    Text(allMachinesLabel)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text("\(online) of \(total) online")
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(minHeight: 52)
            .background(selectionBackground)
            .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .accessibilityLabel(allMachinesLabel)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
    }

    private var selectionBackground: some View {
        RoundedRectangle(cornerRadius: 16, style: .continuous)
            .fill(isSelected ? RNWorkspaceSurfaces.threadSelected(for: palette) : Color.clear)
    }
}

struct FleetMachineRow: View {
    @Environment(\.goatPalette) private var palette
    let machine: FleetMachineSummary
    let isPinned: Bool
    let isSelected: Bool
    let isHub: Bool
    let onSelect: () -> Void
    let onTogglePin: (() -> Void)?

    var body: some View {
        HStack(spacing: 4) {
            Button(action: onSelect) {
                HStack(spacing: 12) {
                    Circle()
                        .fill(FleetRowCopy.dotColor(machine, palette: palette))
                        .frame(width: 10, height: 10)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(machine.label)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            if isHub {
                                Text("Hub")
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Capsule().fill(palette.foreground.color))
                            }
                        }
                        Text(FleetRowCopy.metaLabel(machine))
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(FleetRowCopy.metaColor(machine, palette: palette))
                            .lineLimit(1)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(minHeight: 54)
                .background(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .fill(isSelected ? RNWorkspaceSurfaces.threadSelected(for: palette) : Color.clear)
                )
                .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(machine.label), \(FleetRowCopy.metaLabel(machine))")
            .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)

            if let onTogglePin {
                Button(action: onTogglePin) {
                    Image(systemName: isPinned ? "pin.slash" : "pin")
                        .font(.footnote)
                        .foregroundStyle(isPinned ? palette.foreground.color : palette.iconMuted.color)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isPinned ? "Unpin \(machine.label)" : "Pin \(machine.label)")
                .accessibilityAddTraits(isPinned ? [.isButton, .isSelected] : .isButton)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 2)
    }
}

struct FleetOfflineHubBanner: View {
    @Environment(\.goatPalette) private var palette
    let prompt: FleetHubPrompt
    let onPromote: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(prompt.bannerTitle)
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(prompt.bannerBody)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Button(action: onPromote) {
                Text(prompt.buttonTitle)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.screen.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: 44)
                    .background(Capsule().fill(palette.foreground.color))
            }
            .buttonStyle(.plain)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .padding(.horizontal, 16)
        .padding(.top, 12)
    }
}
