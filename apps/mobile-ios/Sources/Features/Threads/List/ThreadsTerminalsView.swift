import SwiftUI

/// Threads tab Terminals roster. RN copy and behavior, with opaque cards, Dynamic Type,
/// SF Symbols, `goatPalette`, and `GoatTokens`. Missing client data: `ThreadsTerminalsModel`.
public struct ThreadsTerminalsView: View {
    @Environment(\.goatPalette) private var palette
    @State private var statusFilter: ThreadsTerminalStatusFilter = .all

    private let sessions: [TerminalSessionItem]
    private let machines: [MachineSummary]
    private let threadTitles: [String: String]
    private let closes: ThreadsTerminalCloseModel
    private let client: any GoatCoreClientProtocol
    private let onNewTerminal: (() -> Void)?
    private let onOpenTerminal: ((TerminalSessionItem) -> Void)?

    /// `machines` are connected, in display order. Nil hooks hide the new-terminal buttons or leave rows untappable.
    public init(
        sessions: [TerminalSessionItem],
        machines: [MachineSummary],
        threadTitles: [String: String],
        closes: ThreadsTerminalCloseModel,
        client: any GoatCoreClientProtocol,
        onNewTerminal: (() -> Void)?,
        onOpenTerminal: ((TerminalSessionItem) -> Void)?
    ) {
        self.sessions = sessions
        self.machines = machines
        self.threadTitles = threadTitles
        self.closes = closes
        self.client = client
        self.onNewTerminal = onNewTerminal
        self.onOpenTerminal = onOpenTerminal
    }

    public var body: some View {
        let counts = ThreadsTerminalsModel.counts(sessions)
        let groups = ThreadsTerminalsModel.grouped(
            ThreadsTerminalsModel.filter(sessions, by: statusFilter),
            machines: machines
        )
        let ended = sessions.filter { !$0.asksBeforeClose && closes.canClose($0) }.count
        // A List, because only its rows can be swiped.
        List {
            card { header }
            if sessions.isEmpty {
                card { emptyState }
            } else {
                Section {
                    filterStrip(counts)
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                    if ended > 0 { closeEndedButton(ended) }
                }
                if groups.isEmpty {
                    card { filterEmpty }
                } else {
                    ForEach(groups) { group in
                        machineSection(group)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .listSectionSpacing(GoatTokens.Layout.sectionSpacing)
        .contentMargins(.top, 10, for: .scrollContent)
        #endif
        .contentMargins(.bottom, 96, for: .scrollContent)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 1)
        .task(id: Set(sessions.map(\.environmentID))) {
            await closes.loadAccess(environmentIDs: Set(sessions.map(\.environmentID)), client: client)
        }
        .modifier(ThreadsTerminalCloseAlerts(closes: closes, client: client))
    }

    private func card(@ViewBuilder _ content: () -> some View) -> some View {
        Section {
            content()
                .listRowInsets(EdgeInsets())
                .listRowBackground(palette.card.color)
                .listRowSeparator(.hidden)
        }
    }

    private func closeEndedButton(_ count: Int) -> some View {
        Button {
            closes.requestCloseEnded(sessions, machineNames: Dictionary(machines.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first }))
        } label: {
            Text(String(format: TerminalL10n.string(.closeEnded), Int64(count)))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .monospacedDigit()
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(ThreadsTerminalPressStyle())
        .listRowInsets(EdgeInsets(top: 0, leading: 4, bottom: 0, trailing: 4))
        .listRowBackground(Color.clear)
        .listRowSeparator(.hidden)
        .accessibilityIdentifier("threads-terminals-close-ended")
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
            HStack(spacing: WorkspaceChipMetrics.spacing) {
                ForEach(ThreadsTerminalStatusFilter.allCases, id: \.self) { filter in
                    filterChip(filter, count: count(for: filter, in: counts))
                }
            }
        }
        .scrollIndicators(.hidden)
        .scrollClipDisabled()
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
        return Button {
            statusFilter = filter
        } label: {
            WorkspaceChipLabel(label: ThreadsTerminalsModel.filterLabel(filter), count: count, isSelected: active) {
                if filter == .needsYou, count > 0 {
                    Circle()
                        .fill(active ? palette.primaryForeground.color : palette.focus.color)
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                }
            }
        }
        .buttonStyle(WorkspaceChipStyle(isSelected: active, isGlass: true))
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
        .accessibilityIdentifier("threads-terminals-filter-empty")
    }

    private func machineSection(_ group: ThreadsTerminalMachineGroup) -> some View {
        Section {
            ForEach(group.sessions, id: \.rowCompositeID) { session in
                terminalRow(session, machineName: group.machine.name)
                    .listRowInsets(EdgeInsets())
                    .listRowBackground(palette.card.color)
                    .listRowSeparatorTint(palette.border.color)
            }
        } header: {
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
            .textCase(nil)
        }
    }

    private func terminalRow(_ session: TerminalSessionItem, machineName: String) -> some View {
        let headline = ThreadsTerminalsModel.headline(for: session, threadTitles: threadTitles)
        let folder = ThreadsTerminalsModel.folderName(cwd: session.cwd)
        let label = ThreadsTerminalsModel.rowAccessibilityLabel(headline: headline, folder: folder)
        let allowed = closes.canClose(session)
        let close = {
            Task { await closes.requestClose(session, name: headline, machineName: machineName, client: client) }
            return ()
        }
        return HStack(spacing: 0) {
            Group {
                if let onOpenTerminal {
                    Button { onOpenTerminal(session) } label: { rowBody(session) }
                        .buttonStyle(ThreadsTerminalPressStyle())
                } else {
                    rowBody(session).accessibilityElement(children: .ignore)
                }
            }
            .accessibilityLabel(label)
            .accessibilityIdentifier("threads-terminal-\(session.sessionID)")
            Button(action: close) {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(ThreadsTerminalPressStyle())
            // Without permission it stays, dimmed, and says why.
            .opacity(allowed ? 1 : 0.45)
            .accessibilityLabel(String(format: TerminalL10n.string(.closeNamed), headline))
            .accessibilityIdentifier("threads-terminal-close-\(session.sessionID)")
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: allowed && !session.asksBeforeClose) {
            // No destructive role: the List would drop the row before the question is answered.
            Button(GoatL10n.string(.actionClose), systemImage: "xmark", action: close)
                .tint(allowed ? palette.danger.color : palette.iconMuted.color)
        }
        .contextMenu {
            Button(role: .destructive, action: close) { Label(TerminalL10n.string(.closeTerminal), systemImage: "xmark") }
        }
    }

    private func rowBody(_ session: TerminalSessionItem) -> some View {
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
        .padding(.leading, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
        .contentShape(Rectangle())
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

/// The questions and answers of closing.
private struct ThreadsTerminalCloseAlerts: ViewModifier {
    @Bindable var closes: ThreadsTerminalCloseModel
    let client: any GoatCoreClientProtocol

    func body(content: Content) -> some View {
        content
            .alert(
                closes.question?.title ?? "",
                isPresented: Binding(get: { closes.question != nil }, set: { if !$0 { closes.question = nil } }),
                presenting: closes.question
            ) { question in
                Button(GoatL10n.string(.actionClose), role: .destructive) { Task { await closes.confirm(question, client: client) } }
                Button(GoatL10n.string(.actionCancel), role: .cancel) {}
            } message: { Text($0.message) }
            .alert(
                closes.failure?.title ?? "",
                isPresented: Binding(get: { closes.failure != nil }, set: { if !$0 { closes.failure = nil } }),
                presenting: closes.failure
            ) { failure in
                if failure.sessions.isEmpty {
                    Button(GoatL10n.string(.actionDismiss), role: .cancel) {}
                } else {
                    Button(GoatL10n.string(.actionRetry)) { Task { await closes.retry(failure, client: client) } }
                    Button(GoatL10n.string(.actionCancel), role: .cancel) {}
                }
            } message: { Text($0.message) }
    }
}

private extension TerminalSessionItem {
    /// Composite row identity preventing SwiftUI `ForEach` collisions when multiple machines
    /// or threads expose identical raw terminal IDs such as `t1`/`t2` (`P0-11`).
    var rowCompositeID: String {
        "\(environmentID)::\(threadID)::\(sessionID)"
    }
}
