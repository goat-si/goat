import SwiftUI

/// One thread the Fleet tab lists (RN FleetThread, packages/client-runtime/src/state/fleet.ts:424-443).
struct UsageFleetThread: Identifiable, Equatable, Sendable {
    enum State: Equatable, Sendable { case running, attention }

    let id: String
    let machineID: String
    let title: String
    let agent: String?
    let state: State
    let updatedAt: Date?

    /// classifyFleetThread (fleet.ts:79-115): a top-level thread counts while it runs or waits on the user.
    init?(_ thread: ThreadSummary, machineID: String) {
        guard !thread.isArchived, !thread.isHiddenLineageChild else { return nil }
        switch thread.runState {
        case .needsApproval: state = .attention
        case .running: state = .running
        case .idle, .failed: return nil
        }
        id = thread.id
        self.machineID = machineID
        title = thread.title
        agent = SettingsProviderAccountsSelection.label(driver: thread.providerID, instanceID: nil)
        updatedAt = thread.updatedAt
    }

    var route: GoatRoute { .thread(.existing(GoatThreadRef(environmentId: machineID, threadId: id))) }

    func meta(locale: Locale) -> String {
        let label = GoatL10n.string(state == .attention ? .inboxNeedsYou : .botsStatusRunning, locale: locale)
        return [label, agent].compactMap { $0 }.joined(separator: " · ")
    }
}

/// What runs on one machine.
struct UsageFleetMachineWork: Equatable, Sendable {
    static let visibleLimit = 3
    let threads: [UsageFleetThread]
    let running: Int
    let attention: Int

    var hiddenCount: Int { max(0, threads.count - Self.visibleLimit) }
    /// Threads the host counts that this phone has not loaded, so no row can open them.
    var unlistedCount: Int { max(0, running + attention - threads.count) }

    func visible(expanded: Bool) -> [UsageFleetThread] {
        expanded ? threads : Array(threads.prefix(Self.visibleLimit))
    }
}

struct UsageFleetWork: Equatable, Sendable {
    let machines: [String: UsageFleetMachineWork]

    /// A machine that is not connected lists nothing: its last known threads may have finished.
    init(snapshot: WorkspaceSnapshot) {
        let known = Set(snapshot.machines.map(\.id))
        let idByName = Dictionary(snapshot.machines.map { ($0.name, $0.id) }, uniquingKeysWith: { first, _ in first })
        // A thread can name its machine by another id (WorkspaceViewModel.canonicalMachineID).
        let threads = snapshot.threads.compactMap { thread in
            UsageFleetThread(thread, machineID: known.contains(thread.machineID) ? thread.machineID : idByName[thread.machineName] ?? thread.machineID)
        }
        let byMachine = Dictionary(grouping: threads, by: \.machineID)
        var machines: [String: UsageFleetMachineWork] = [:]
        for machine in snapshot.machines where machines[machine.id] == nil {
            guard machine.status == .online || machine.status == .degraded else {
                machines[machine.id] = UsageFleetMachineWork(threads: [], running: 0, attention: 0)
                continue
            }
            let threads = (byMachine[machine.id] ?? []).sorted { left, right in
                if left.state != right.state { return left.state == .attention }
                let leftTime = left.updatedAt?.timeIntervalSince1970 ?? 0
                let rightTime = right.updatedAt?.timeIntervalSince1970 ?? 0
                return leftTime == rightTime ? left.id < right.id : leftTime > rightTime
            }
            let running = threads.count { $0.state == .running }
            machines[machine.id] = UsageFleetMachineWork(
                threads: threads, running: max(running, machine.runningCount ?? 0),
                attention: max(threads.count - running, machine.waitingCount ?? 0)
            )
        }
        self.machines = machines
    }
}

/// Where the Fleet tab reads threads and provider limits. The Settings page registry provides it.
struct UsageFleetSource: Sendable {
    let client: any GoatCoreClientProtocol

    @MainActor
    func loadWork() async throws -> UsageFleetWork {
        UsageFleetWork(snapshot: try await client.loadWorkspaceSnapshot())
    }

    /// Fires once at the start and once per burst of workspace changes.
    func changes() -> AsyncStream<Void> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                continuation.yield()
                for await _ in NotificationCenter.default.notifications(named: .goatLiveWorkspaceDidChange).map({ _ in () }) {
                    continuation.yield()
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

private struct UsageFleetSourceKey: EnvironmentKey {
    static let defaultValue: UsageFleetSource? = nil
}

extension EnvironmentValues {
    var usageFleetSource: UsageFleetSource? {
        get { self[UsageFleetSourceKey.self] }
        set { self[UsageFleetSourceKey.self] = newValue }
    }
}

/// The least that is left of one provider account on a machine.
struct UsageFleetQuotaLine: Identifiable, Equatable {
    let id: String
    let name: String
    let windowLabel: String
    let percentLeft: Int
    let isLastKnown: Bool
}

extension UsageViewModel {
    /// A paired machine reports its own limits. A relayed one has them in the fleet feed or its last ledger.
    func fleetQuotaLines(for machineID: String, feed: UsageFleetLimitsFeed?) -> [UsageFleetQuotaLine] {
        let readings: [UsageFleetProviderReading]
        if let environment = snapshot.environments.first(where: { $0.id == machineID }) {
            readings = environment.limits.map { UsageFleetProviderReading(account: $0, isLastKnown: !environment.connected) }
        } else if let peer = snapshot.peers.first(where: { $0.id == machineID }) {
            let live = feed?.readings(for: peer) ?? []
            readings = (live.isEmpty
                ? (snapshot.peerLimits[peer.id] ?? []).map { UsageFleetProviderReading(account: $0, isLastKnown: false) }
                : live).map { UsageFleetProviderReading(account: $0.account, isLastKnown: $0.isLastKnown || !peer.online) }
        } else {
            return []
        }
        return readings.compactMap { reading in
            guard let window = reading.account.windows.max(by: { $0.usedPercent < $1.usedPercent }) else { return nil }
            let name = reading.account.name
            return UsageFleetQuotaLine(
                id: reading.id, name: name.contains("@") ? UsageFormatting.maskedAccount(name) : name, windowLabel: window.label,
                percentLeft: UsageFormatting.percentLeft(usedPercent: window.usedPercent), isLastKnown: reading.isLastKnown
            )
        }
    }
}

struct UsageFleetPane: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.usageFleetSource) private var source
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable var viewModel: UsageViewModel
    var onOpenConnections: () -> Void
    var onStartThread: () -> Void
    /// Nil opens the thread in the app navigator.
    var onOpenThread: ((UsageFleetThread) -> Void)?
    @State private var work: UsageFleetWork?
    @State private var limits: UsageFleetLimitsFeed?
    @State private var expandedMachines: Set<String> = []

    /// Every relayed machine is on this tab, whatever the other tabs filter.
    private var limitHosts: [String] {
        guard scenePhase != .background else { return [] }
        return Set(viewModel.snapshot.peers.map(\.viaEnvironmentID)).filter { !$0.isEmpty }.sorted()
    }

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let machines = viewModel.snapshot.fleetMachines
        let running = machines.reduce(0) { $0 + runningCount($1) }
        let attention = machines.reduce(0) { $0 + attentionCount($1) }
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                UsageTabPicker(viewModel: viewModel)
                if !viewModel.snapshot.peers.isEmpty {
                    VStack(spacing: 0) {
                        ForEach(Array(viewModel.snapshot.peers.enumerated()), id: \.element.id) { index, peer in
                            if index > 0 {
                                Divider().overlay(palette.hairlineColor)
                            }
                            Button {
                                viewModel.selectFleetPeer(peer)
                            } label: {
                                HStack {
                                    Text(peer.name.isEmpty ? peer.id : peer.name)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Spacer()
                                    Text(peer.online ? GoatL10n.sourceText("Tokens & cost") : GoatL10n.string(.commonOffline, locale: effectiveLocale))
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    Image(systemName: "chevron.right")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(palette.iconMuted.color)
                                }
                                .padding(.horizontal, 16)
                                .padding(.vertical, 12)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                }
                if machines.isEmpty {
                    empty(
                        title: GoatL10n.sourceText("No machine connected"),
                        detail: GoatL10n.sourceText("Fleet lists the threads running on the machines this phone is connected to. Check your network, or reconnect in Connections."),
                        action: GoatL10n.sourceText("Open Connections"),
                        onAction: onOpenConnections
                    )
                } else if running == 0 && attention == 0 {
                    empty(
                        title: GoatL10n.sourceText("Nothing running"),
                        detail: machines.count == 1
                            ? GoatL10n.sourceText("No thread is running on your 1 machine.")
                            : GoatL10n.sourceText("No thread is running on your \(machines.count) machines."),
                        action: GoatL10n.string(.actionNewThread, locale: effectiveLocale),
                        onAction: onStartThread
                    )
                } else {
                    HStack {
                        stat(GoatL10n.string(.botsStatusRunning, locale: effectiveLocale), running)
                        stat(GoatL10n.string(.inboxNeedsYou, locale: effectiveLocale), attention)
                        stat(GoatL10n.string(.machinesTitle, locale: effectiveLocale), machines.count)
                    }
                    .padding(16)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("\(running) \(GoatL10n.string(.botsStatusRunning, locale: effectiveLocale)), \(attention) \(GoatL10n.string(.inboxNeedsYou, locale: effectiveLocale)), \(machines.count) \(GoatL10n.string(.machinesTitle, locale: effectiveLocale))")
                }
                LazyVStack(spacing: 12) {
                    ForEach(machines) { machine in
                        machineCard(machine, locale: effectiveLocale)
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 24)
        }
        .background(palette.screen.color)
        .refreshable {
            await viewModel.refresh()
            await reloadWork()
        }
        .task(id: scenePhase == .background) { await followWork() }
        .task(id: limitHosts) { await followLimits() }
    }

    private func runningCount(_ machine: UsageFleetMachine) -> Int { work?.machines[machine.id]?.running ?? machine.runningCount }
    private func attentionCount(_ machine: UsageFleetMachine) -> Int { work?.machines[machine.id]?.attention ?? machine.needsAttention }

    private func followWork() async {
        guard let source, scenePhase != .background else { return }
        for await _ in source.changes() {
            await reloadWork()
            // The workspace changes many times a second while a thread streams.
            do { try await Task.sleep(for: .seconds(1)) } catch { return }
        }
    }

    /// A failed read keeps the rows on screen.
    private func reloadWork() async {
        guard let source, let next = try? await source.loadWork(), !Task.isCancelled, next != work else { return }
        work = next
    }

    private func followLimits() async {
        guard let source else { return }
        let feed = limits ?? UsageFleetLimitsFeed.live(source.client)
        limits = feed
        await feed?.follow(hosts: limitHosts)
    }

    private func open(_ thread: UsageFleetThread) {
        if let onOpenThread {
            onOpenThread(thread)
        } else {
            navigator?.openThreadPreservingBotOrigin(thread.route)
        }
    }

    private func machineCard(_ machine: UsageFleetMachine, locale: Locale) -> some View {
        let threads = work?.machines[machine.id]
        let quotas = viewModel.fleetQuotaLines(for: machine.id, feed: limits)
        return VStack(alignment: .leading, spacing: 0) {
            machineHeader(machine, locale: locale)
            if let threads, !threads.threads.isEmpty {
                let expanded = expandedMachines.contains(machine.id)
                ForEach(threads.visible(expanded: expanded)) { thread in
                    divider
                    threadRow(thread, locale: locale)
                }
                if threads.hiddenCount > 0 {
                    divider
                    expandButton(machine, hidden: threads.hiddenCount, expanded: expanded, locale: locale)
                }
            }
            if let unlisted = threads?.unlistedCount, unlisted > 0 {
                Text(SettingsL10n.pair(
                    en: "\(unlisted) more not loaded on this phone", ko: "이 휴대폰에 불러오지 않은 스레드 \(unlisted)개", locale: locale
                ))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .monospacedDigit()
                .padding(.horizontal, 16)
                .padding(.bottom, 12)
            }
            if !quotas.isEmpty {
                divider
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(quotas) { quotaRow($0, locale: locale) }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }

    private func machineHeader(_ machine: UsageFleetMachine, locale: Locale) -> some View {
        let running = runningCount(machine)
        let attention = attentionCount(machine)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(machine.name)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                if attention > 0 {
                    Text("\(attention) \(GoatL10n.string(.inboxNeedsYou, locale: locale))")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.attention.color)
                        .monospacedDigit()
                }
            }
            Text([
                running > 0 ? "\(running) \(GoatL10n.string(.botsStatusRunning, locale: locale))" : GoatL10n.string(.botsStatusIdle, locale: locale),
                machine.statusLabel,
            ].joined(separator: " · "))
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .monospacedDigit()
            if let totals = machineLedgerTotals(for: machine.id), totals.totalTokens > 0 || totals.costUsd > 0 {
                Text("\(UsageFormatting.formatTokens(totals.totalTokens)) \(GoatL10n.string(.usageTokens, locale: locale)) · \(UsageFormatting.formatUsd(totals.costUsd))")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .monospacedDigit()
            }
        }
        .padding(16)
        .accessibilityElement(children: .combine)
    }

    private var divider: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
            .padding(.leading, 16)
    }

    private func threadRow(_ thread: UsageFleetThread, locale: Locale) -> some View {
        Button { open(thread) } label: {
            HStack(spacing: 12) {
                Image(systemName: thread.state == .attention ? "exclamationmark.circle" : "circle.dashed")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle((thread.state == .attention ? palette.attention : palette.iconMuted).color)
                    .frame(width: 16)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(thread.title)
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    Text(thread.meta(locale: locale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(thread.title), \(thread.meta(locale: locale))")
    }

    private func expandButton(_ machine: UsageFleetMachine, hidden: Int, expanded: Bool, locale: Locale) -> some View {
        Button {
            if expanded { expandedMachines.remove(machine.id) } else { expandedMachines.insert(machine.id) }
        } label: {
            HStack {
                Text(expanded
                    ? SettingsL10n.pair(en: "Show less", ko: "접기", locale: locale)
                    : SettingsL10n.pair(en: "Show \(hidden) more", ko: "\(hidden)개 더 보기", locale: locale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .monospacedDigit()
                Spacer()
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .rotationEffect(.degrees(expanded ? 180 : 0))
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func quotaRow(_ line: UsageFleetQuotaLine, locale: Locale) -> some View {
        HStack(spacing: 8) {
            Text("\(line.name) · \(line.windowLabel)")
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            if line.isLastKnown {
                Text(SettingsL10n.pair(en: "Last known", ko: "마지막 확인", locale: locale))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Text(UsageFormatting.percentLeftLabel(line.percentLeft))
                .foregroundStyle((line.percentLeft <= 10 ? palette.danger : palette.foreground).color)
                .monospacedDigit()
        }
        .font(GoatTokens.Typography.caption)
        .accessibilityElement(children: .combine)
    }

    private func machineLedgerTotals(for machineID: String) -> UsageTotals? {
        if let env = viewModel.snapshot.environments.first(where: { $0.id == machineID }), env.hasSavedTotals {
            return env.totals
        }
        if let row = viewModel.snapshot.fleetLedgerMachines.first(where: { $0.id == machineID }),
           row.status == .reporting {
            return row.totals
        }
        if let peerLedger = viewModel.snapshot.peerLedgers[machineID], peerLedger.hasSavedTotals {
            return peerLedger.totals
        }
        return nil
    }

    private func stat(_ label: String, _ value: Int) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Text("\(value)")
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .monospacedDigit()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func empty(title: String, detail: String, action: String, onAction: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            Button(action: onAction) {
                SettingsPrimaryPillLabel(title: action, compact: true)
            }
            .buttonStyle(.plain)
            .padding(.top, 4)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(20)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }
}
