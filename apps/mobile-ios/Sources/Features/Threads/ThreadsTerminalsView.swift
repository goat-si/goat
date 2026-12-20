import SwiftUI

/// Threads tab Terminals roster. RN copy and behavior, with opaque cards, Dynamic Type,
/// SF Symbols, `goatPalette`, and `GoatTokens`. Missing client data: `ThreadsTerminalsModel`.
public struct ThreadsTerminalsView: View {
    @Environment(\.goatPalette) private var palette
    @State private var statusFilter: ThreadsTerminalStatusFilter = .all

    private let sessions: [TerminalSessionItem]
    private let machines: [MachineSummary]
    private let threadTitles: [String: String]
    private let onNewTerminal: (() -> Void)?
    private let onOpenTerminal: ((TerminalSessionItem) -> Void)?

    /// `machines` are connected, in display order. Nil hooks hide the new-terminal buttons or leave rows untappable.
    public init(
        sessions: [TerminalSessionItem],
        machines: [MachineSummary],
        threadTitles: [String: String],
        onNewTerminal: (() -> Void)?,
        onOpenTerminal: ((TerminalSessionItem) -> Void)?
    ) {
        self.sessions = sessions
        self.machines = machines
        self.threadTitles = threadTitles
        self.onNewTerminal = onNewTerminal
        self.onOpenTerminal = onOpenTerminal
    }

    public var body: some View {
        let counts = ThreadsTerminalsModel.counts(sessions)
        let groups = ThreadsTerminalsModel.grouped(
            ThreadsTerminalsModel.filter(sessions, by: statusFilter),
            machines: machines
        )
        ScrollView {
            LazyVStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                header
                if !sessions.isEmpty {
                    filterStrip(counts)
                }
                if sessions.isEmpty {
                    emptyState
                } else if groups.isEmpty {
                    filterEmpty
                } else {
                    ForEach(groups) { group in
                        machineSection(group)
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 10)
            .padding(.bottom, 96)
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 10) {
                symbolTile(side: 34, symbolSize: 16, corner: 9, tint: palette.foreground.color)
                VStack(alignment: .leading, spacing: 2) {
                    Text(ThreadsTerminalsModel.screenTitle)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    HStack(spacing: 6) {
                        Circle()
                            .fill((machines.isEmpty ? palette.iconMuted : palette.statusOnline).color)
                            .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                            .accessibilityHidden(true)
                        Text(ThreadsTerminalsModel.connectedSummary(machineNames: machines.map(\.name)))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if let onNewTerminal {
                    GoatPrimaryButton(
                        ThreadsTerminalsModel.newTerminalTitle,
                        systemImage: "plus",
                        action: onNewTerminal
                    )
                }
            }
            if machines.count > 1 {
                machineChips
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
        .accessibilityIdentifier("threads-terminals-header")
    }

    private var machineChips: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 6) {
                ForEach(machines) { machine in
                    HStack(spacing: 6) {
                        Circle()
                            .fill(palette.statusOnline.color)
                            .frame(width: 6, height: 6)
                            .accessibilityHidden(true)
                        Text(machine.name)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(sessionCount(on: machine))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .monospacedDigit()
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(palette.groupedCard.color, in: Capsule())
                }
            }
        }
        .scrollIndicators(.hidden)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func sessionCount(on machine: MachineSummary) -> String {
        String(sessions.reduce(into: 0) { total, session in
            if session.environmentID == machine.id { total += 1 }
        })
    }

    private func filterStrip(
        _ counts: (all: Int, needsYou: Int, running: Int, exited: Int)
    ) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(ThreadsTerminalStatusFilter.allCases, id: \.self) { filter in
                    filterChip(filter, count: count(for: filter, in: counts))
                }
            }
            .padding(.vertical, 2)
        }
        .scrollIndicators(.hidden)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func count(
        for filter: ThreadsTerminalStatusFilter,
        in counts: (all: Int, needsYou: Int, running: Int, exited: Int)
    ) -> Int {
        switch filter {
        case .all:
            return counts.all
        case .needsYou:
            return counts.needsYou
        case .running:
            return counts.running
        case .exited:
            return counts.exited
        }
    }

    private func filterChip(_ filter: ThreadsTerminalStatusFilter, count: Int) -> some View {
        let active = statusFilter == filter
        let labelInk = active ? palette.primaryForeground.color : palette.foreground.color
        let countInk = active ? palette.primaryForeground.color : palette.foregroundMuted.color
        return Button {
            statusFilter = filter
        } label: {
            HStack(spacing: 6) {
                if filter == .needsYou, count > 0 {
                    Circle()
                        .fill(active ? palette.primaryForeground.color : palette.focus.color)
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                }
                Text(ThreadsTerminalsModel.filterLabel(filter))
                    .font(.footnote.weight(active ? .semibold : .medium))
                    .foregroundStyle(labelInk)
                Text(String(count))
                    .font(.caption)
                    .foregroundStyle(countInk)
                    .monospacedDigit()
            }
            .padding(.horizontal, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(active ? palette.primary.color : palette.card.color, in: Capsule())
            .overlay {
                Capsule()
                    .strokeBorder(active ? palette.primary.color : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            }
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : AccessibilityTraits())
        .accessibilityIdentifier("threads-terminals-filter-\(filter.rawValue)")
    }

    private var emptyState: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(ThreadsTerminalsModel.emptyTitle)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(ThreadsTerminalsModel.emptyDetail)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            if let onNewTerminal {
                GoatPrimaryButton(
                    ThreadsTerminalsModel.openNewTerminalTitle,
                    systemImage: "terminal",
                    action: onNewTerminal
                )
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private var filterEmpty: some View {
        VStack(spacing: 10) {
            Text(ThreadsTerminalsModel.filterEmptyMessage)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            GoatSecondaryButton(ThreadsTerminalsModel.showAllTerminalsTitle) {
                statusFilter = .all
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity)
        .goatCardStyle(palette)
        .accessibilityIdentifier("threads-terminals-filter-empty")
    }

    private func machineSection(_ group: ThreadsTerminalMachineGroup) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Circle()
                    .fill(palette.statusOnline.color)
                    .frame(width: 6, height: 6)
                    .accessibilityHidden(true)
                Text(group.machine.name)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text(String(group.sessions.count))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .monospacedDigit()
            }
            .padding(.horizontal, 4)
            VStack(spacing: 0) {
                ForEach(Array(group.sessions.enumerated()), id: \.element.rowCompositeID) { index, session in
                    terminalRow(session, showsDivider: index > 0)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        }
    }

    @ViewBuilder
    private func terminalRow(_ session: TerminalSessionItem, showsDivider: Bool) -> some View {
        let headline = ThreadsTerminalsModel.headline(for: session, threadTitles: threadTitles)
        let folder = ThreadsTerminalsModel.folderName(cwd: session.cwd)
        let label = ThreadsTerminalsModel.rowAccessibilityLabel(headline: headline, folder: folder)
        if let onOpenTerminal {
            Button {
                onOpenTerminal(session)
            } label: {
                rowBody(session, showsDivider: showsDivider)
            }
            .buttonStyle(ThreadsTerminalPressStyle())
            .accessibilityLabel(label)
            .accessibilityIdentifier("threads-terminal-\(session.sessionID)")
        } else {
            rowBody(session, showsDivider: showsDivider)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityIdentifier("threads-terminal-\(session.sessionID)")
        }
    }

    private func rowBody(_ session: TerminalSessionItem, showsDivider: Bool) -> some View {
        let badge = ThreadsTerminalsModel.badge(for: session)
        let ended = badge.kind == .exited
        return HStack(spacing: 12) {
            symbolTile(side: 32, symbolSize: 15, corner: 8, tint: ended ? palette.foregroundMuted.color : palette.foreground.color)
            VStack(alignment: .leading, spacing: 2) {
                Text(ThreadsTerminalsModel.headline(for: session, threadTitles: threadTitles))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(ThreadsTerminalsModel.detail(for: session))
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 5) {
                if badge.kind == .needsYou {
                    Circle()
                        .fill(palette.focus.color)
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                }
                Text(badge.label)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(ended ? palette.foregroundMuted.color : palette.foreground.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(palette.groupedCard.color, in: Capsule())
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
        .overlay(alignment: .top) {
            if showsDivider {
                Rectangle()
                    .fill(palette.border.color)
                    .frame(height: GoatTokens.Layout.borderWidth)
            }
        }
    }

    private func symbolTile(side: CGFloat, symbolSize: CGFloat, corner: CGFloat, tint: Color) -> some View {
        RoundedRectangle(cornerRadius: corner, style: .continuous)
            .fill(palette.groupedCard.color)
            .frame(width: side, height: side)
            .overlay {
                Image(systemName: "terminal")
                    .font(.system(size: symbolSize))
                    .foregroundStyle(tint)
            }
            .accessibilityHidden(true)
    }
}

private struct ThreadsTerminalPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? 0.72 : 1)
    }
}

private extension TerminalSessionItem {
    /// Composite row identity preventing SwiftUI `ForEach` collisions when multiple machines
    /// or threads expose identical raw terminal IDs such as `t1`/`t2` (`P0-11`).
    var rowCompositeID: String {
        "\(environmentID)::\(threadID)::\(sessionID)"
    }
}
