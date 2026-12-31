import Foundation
import Observation

/// Screen-local Usage state. A new view model is a new screen: nothing is written to disk.
/// React Native keeps the same choices in `useState` (`UsageRouteScreen.tsx:112-126`).
@Observable
@MainActor
public final class UsageViewModel {
    public private(set) var range: UsageRange = .sevenDays { didSet { updateSeries() } }
    public private(set) var metric: UsageChartMetric = .tokens
    public private(set) var chartKind: UsageChartKind = .bar
    public private(set) var longRangeView: UsageLongRangeView = .heatmap
    public private(set) var selectedDayKey: String?
    public private(set) var selectedEnvironmentIDs: Set<String>? { didSet { updateSeries() } }
    public private(set) var selectedPeer: UsagePeer? { didSet { updateSeries() } }
    public private(set) var snapshot: UsageSnapshot { didSet { updateSeries() } }
    public private(set) var isRefreshing = false
    public private(set) var isLoading = false
    public private(set) var loadError: String?
    /// Computers whose last limits refresh failed.
    private var limitsRefreshFailedIDs: Set<String> = []
    public private(set) var resetCreditStatus: String?
    private(set) var resetCreditResult: UsageResetCreditResult?
    public private(set) var resetCreditIsError = false
    public private(set) var resettingAccountID: String?

    private let service: (any UsageServiceProtocol)?
    private let tabParam: String?
    private var choice: UsageTab?
    private var scopeIsFleet = false { didSet { updateSeries() } }
    private var reloadGeneration = 0
    private var peerReloadGeneration = 0
    @ObservationIgnored private var rangeReloadTask: Task<Void, Never>?
    @ObservationIgnored private var peerReloadTask: Task<Void, Never>?
    @ObservationIgnored private var activeRangeReloadToken: UInt64?
    @ObservationIgnored private var nextRangeReloadToken: UInt64 = 0
    /// The time the current window was chosen. A range change or refresh reads the clock again, like RN's
    /// usageRangeWindow(range) in selectWindow and refreshWindow (UsageRouteScreen.tsx:372-391).
    public private(set) var now: Date { didSet { updateSeries() } }
    public let timeZone: TimeZone
    @ObservationIgnored private let clock: @MainActor () -> Date

    public init(
        service: (any UsageServiceProtocol)? = nil,
        tabParam: String? = nil,
        now: Date? = nil,
        timeZone: TimeZone = .current,
        initialSnapshot: UsageSnapshot = .noEnvironments,
        clock: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.service = service
        self.tabParam = tabParam
        // A fixed now pins the clock (previews, evidence and tests).
        if let now {
            self.clock = { now }
        } else {
            self.clock = clock
        }
        self.now = self.clock()
        self.timeZone = timeZone
        self.snapshot = initialSnapshot
        guard !initialSnapshot.environments.isEmpty else { return }
        let input = seriesInput(of: initialSnapshot)
        series = (input, input.project())
    }

    public var fleetVisible: Bool {
        !snapshot.peers.isEmpty || showsFleetTab(snapshot.environments.map(\.fleetEnvironment))
    }

    public var tabOptions: [UsageTabOption] {
        usageTabOptions(fleetVisible: fleetVisible)
    }

    public var tab: UsageTab {
        let pairedFleetVisible = showsFleetTab(snapshot.environments.map(\.fleetEnvironment))
        return resolveUsageTab(choice: choice, param: tabParam ?? (pairedFleetVisible ? nil : "limits"), fleetVisible: fleetVisible)
    }

    public var chartKindOptions: [UsageChartKind] {
        UsageChartKind.options(for: range)
    }

    public var displayedChartKind: UsageChartKind {
        if heatmapRangeOf(range) != nil, longRangeView == .heatmap {
            return .heatmap
        }
        return chartKind == .heatmap ? .bar : chartKind
    }

    /// The window a load asks for. It follows the selected range.
    public var window: UsageWindow {
        usageRangeWindow(range, now: now, timeZone: timeZone)
    }

    public var selectedEnvironments: [UsageEnvironmentRecord] { environments(of: snapshot) }

    private func environments(of snapshot: UsageSnapshot) -> [UsageEnvironmentRecord] {
        if selectedPeer != nil { return [] }
        guard let selectedEnvironmentIDs else { return snapshot.environments }
        return snapshot.environments.filter { selectedEnvironmentIDs.contains($0.id) }
    }

    /// Names of the shown computers whose limits are old because they could not check again (RN `failedLabels`).
    public var limitsRefreshFailedLabels: [String] {
        selectedEnvironments.filter { limitsRefreshFailedIDs.contains($0.id) }.map(\.label)
    }

    /// The numbers and the chart in each metric, with what they were made of.
    private var series: (input: SeriesInput, byMetric: [UsageChartMetric: UsageSeries])?
    @ObservationIgnored private var seriesTask: Task<Void, Never>?

    private struct SeriesInput: Equatable, Sendable {
        let sources: [UsageEnvironmentRecord]
        let range: UsageRange, today: String

        func project() -> [UsageChartMetric: UsageSeries] {
            UsageChartMetric.allCases.reduce(into: [:]) { byMetric, metric in
                var series = UsageRustBridge.series(of: sources, range: range, metric: metric, today: today) ?? .empty
                series.totals.addCostSplits(of: sources)
                byMetric[metric] = series
            }
        }

        /// Two years of five computers take longer than a frame.
        func projectInBackground() async -> [UsageChartMetric: UsageSeries] {
            await Task.detached(priority: .userInitiated) { project() }.value
        }
    }

    public var merged: UsageSeries { series?.byMetric[metric] ?? .empty }

    /// The task starts after the caller has made all its changes.
    private func updateSeries() {
        seriesTask?.cancel()
        seriesTask = Task { [weak self] in
            guard let self, !Task.isCancelled else { return }
            let input = seriesInput(of: snapshot)
            guard input != series?.input else { return }
            let byMetric = await input.projectInBackground()
            guard !Task.isCancelled else { return }
            series = (input, byMetric)
        }
    }

    private func seriesInput(of snapshot: UsageSnapshot) -> SeriesInput {
        SeriesInput(sources: countedUsage(shownUsage(in: snapshot)), range: range, today: usageDayKey(now, timeZone: timeZone))
    }

    private func shownUsage(in snapshot: UsageSnapshot) -> [UsageEnvironmentRecord] {
        if let selectedPeer { return snapshot.peerLedgers[selectedPeer.id].map { [$0] } ?? [] }
        guard scopeIsFleet, let totals = snapshot.fleetTotals else { return environments(of: snapshot) }
        return [UsageEnvironmentRecord(
            id: "fleet", label: "", enabled: true, connected: true, daily: snapshot.fleetDaily, hourly: snapshot.fleetHourly,
            totals: totals, providers: snapshot.fleetProviders
        )]
    }

    public var mergedTokens: Int { merged.totals.totalTokens }
    public var mergedCostUsd: Double { merged.totals.costUsd }
    public var chatGPTUsageAccounts: [String] {
        var seen = Set<String>()
        return selectedEnvironments.flatMap(\.chatGPTUsageAccounts).filter { seen.insert($0).inserted }
    }
    /// `UsageRouteScreen.tsx:189-216`.
    public var periodOnlyModel: UsageModelRow? {
        let series = merged
        guard !scopeIsFleet, series.models.count == 1,
              series.totals.totalTokens > 0 || series.totals.costUsd > 0,
              let model = series.models.first?.row else { return nil }
        let summaries = selectedEnvironments.compactMap(\.modelChartData)
        let matches: (UsageModelIdentity) -> Bool = { $0.model == model.model && $0.provider == model.provider }
        guard summaries.allSatisfy({ summary in
            if summary.buckets.isEmpty && summary.periodModels.isEmpty { return true }
            guard let filter = summary.filter, filter.count == 1, let entry = filter.first else { return false }
            return entry.model == model.model && (entry.provider == nil || entry.provider == model.provider)
        }), summaries.allSatisfy({ !$0.buckets.contains(where: matches) }),
            summaries.contains(where: { $0.periodModels.contains(where: matches) }) else { return nil }
        return model
    }
    public var showsCostBreakdown: Bool { mergedCostUsd > 0 }

    /// The host that reads the usage of the other machines.
    private var ledgerHostName: String { snapshot.fleetLedgerHost ?? GoatL10n.sourceText("The connected host") }

    public var tokensPhase: UsageTokensPhase {
        if let selectedPeer {
            if snapshot.peerLedgers[selectedPeer.id] != nil { return .content }
            let name = selectedPeer.name.isEmpty ? selectedPeer.id : selectedPeer.name
            switch snapshot.fleetLedgerStatus {
            case .unsupported:
                return .message(GoatL10n.sourceText("\(ledgerHostName) runs an older build that can't read other machines' usage. Update GOAT there to see it."))
            case .loading: return .loading(GoatL10n.sourceText("Reading \(name)…"))
            case .failed: return .message(GoatL10n.sourceText("Couldn't read \(name)'s usage. Try again."))
            case .ready, nil:
                let status = snapshot.fleetLedgerMachines.first { $0.id == selectedPeer.id }?.status
                return .message(status == .unsupported
                    ? GoatL10n.sourceText("\(name) runs an older build that doesn't share its usage. Update GOAT there to see it.")
                    : GoatL10n.sourceText("\(name) didn't answer. It may be offline or asleep."))
            }
        }
        return makeTokensPhase(snapshot: snapshot, selected: selectedEnvironments, isLoading: isLoading, loadError: loadError)
    }

    /// Peers rendered as full limit sections: the explicitly selected peer (even if empty), or
    /// when viewing all environments, ONLY peers that actually report limit readings so large fleets
    /// never clutter the Limits screen with 20 empty "No reading" cards.
    public var visibleLimitPeers: [UsagePeer] {
        if let selectedPeer { return [selectedPeer] }
        guard selectedEnvironmentIDs == nil else { return [] }
        return snapshot.peers.filter { !(snapshot.peerLimits[$0.id] ?? []).isEmpty }
    }

    /// Fleet peers with no limit readings when viewing all environments, collapsed into a single
    /// compact summary disclosure row in `UsageLimitsPane`.
    public var emptyLimitPeers: [UsagePeer] {
        guard selectedPeer == nil, selectedEnvironmentIDs == nil else { return [] }
        return snapshot.peers.filter { (snapshot.peerLimits[$0.id] ?? []).isEmpty }
    }

    public var limitsMessage: String? {
        if let selectedPeer {
            if !(snapshot.peerLimits[selectedPeer.id] ?? []).isEmpty { return nil }
            return selectedPeer.online ? GoatL10n.sourceText("No reading") : GoatL10n.sourceText("Offline")
        }
        if !limitAccounts.isEmpty { return nil }
        if selectedEnvironments.isEmpty {
            return GoatL10n.sourceText("Select an environment to see limits.")
        }
        return GoatL10n.sourceText("No provider on the selected environments reports subscription limits.")
    }

    public var showsEnvironmentFilter: Bool {
        tab != .fleet && (!snapshot.environments.isEmpty || selectedEnvironmentIDs != nil)
    }

    public var showsAllMachines: Bool {
        tab == .usage
            && !snapshot.peers.isEmpty
            && snapshot.environments.contains { $0.connected && $0.canReadDiagnostics }
    }

    public var allEnvironmentsSelected: Bool {
        selectedEnvironmentIDs == nil && selectedPeer == nil && (!scopeIsFleet || tab == .limits)
    }

    public var allMachinesSelected: Bool { scopeIsFleet }

    public var fleetLedgerNotice: String? {
        guard scopeIsFleet, let status = snapshot.fleetLedgerStatus else { return nil }
        switch status {
        case .ready: return nil
        case .loading: return GoatL10n.sourceText("Reading every machine…")
        case .failed: return GoatL10n.sourceText("Couldn't read the other machines' usage. Try again.")
        case .unsupported:
            return GoatL10n.sourceText("\(ledgerHostName) runs an older build that can't read other machines' usage. Update GOAT there to see it.")
        }
    }

    public var showsLiveThreadSnapshots: Bool {
        !scopeIsFleet && selectedPeer == nil && !selectedEnvironments.isEmpty && selectedEnvironments.allSatisfy(\.isSnapshot)
    }

    public func selectTab(_ tab: UsageTab) {
        choice = tab
    }

    /// RN UsageRouteScreen.tsx:534-543 selects the peer and clears the environment filter.
    public func selectFleetPeer(_ peer: UsagePeer) {
        selectPeer(peer)
        choice = .usage
    }

    public func selectPeer(_ peer: UsagePeer) {
        peerReloadTask?.cancel()
        peerReloadTask = nil
        // P1-7: When tapping a "By machine" row that belongs to a directly paired environment
        // (passed with `viaEnvironmentID: ""`), switch to that environment instead of querying it as a peer.
        if peer.viaEnvironmentID.isEmpty,
           snapshot.environments.contains(where: { $0.id == peer.id }),
           !snapshot.peers.contains(where: { $0.id == peer.id }) {
            selectedPeer = nil
            scopeIsFleet = false
            selectedEnvironmentIDs = [peer.id]
            return
        }
        // P1-7: Resolve missing `viaEnvironmentID` from known `snapshot.peers` before dispatching.
        let resolvedPeer: UsagePeer = {
            if !peer.viaEnvironmentID.isEmpty { return peer }
            if let known = snapshot.peers.first(where: { $0.id == peer.id }) {
                return known
            }
            return peer
        }()
        selectedEnvironmentIDs = nil
        scopeIsFleet = false
        selectedPeer = resolvedPeer
        loadSelectedPeerIfNeeded(forceRefresh: false)
    }

    private func loadSelectedPeerIfNeeded(forceRefresh: Bool) {
        peerReloadTask?.cancel()
        peerReloadTask = nil
        guard let service, let peer = selectedPeer, peer.online, !peer.viaEnvironmentID.isEmpty else { return }
        let existing = snapshot.peerLedgers[peer.id]
        let needsDetail = forceRefresh
            || existing == nil
            || (existing?.daily.isEmpty == true && existing?.providers.isEmpty == true)
        guard needsDetail else { return }
        peerReloadGeneration += 1
        let expectedPeerGen = peerReloadGeneration
        let expectedReloadGen = reloadGeneration
        let expectedWindow = window
        peerReloadTask = Task { [weak self] in
            guard let self, !Task.isCancelled else { return }
            let outcome = await service.loadPeerUsage(peer: peer, window: expectedWindow, forceRefresh: forceRefresh)
            guard !Task.isCancelled,
                  self.selectedPeer?.id == peer.id,
                  self.peerReloadGeneration == expectedPeerGen,
                  self.reloadGeneration == expectedReloadGen,
                  self.window == expectedWindow else {
                return
            }
            var next = self.snapshot
            switch outcome {
            case .ready(let record):
                next.peerLedgers[peer.id] = record
                if let idx = next.fleetLedgerMachines.firstIndex(where: { $0.id == peer.id }) {
                    next.fleetLedgerMachines[idx].status = .reporting
                    next.fleetLedgerMachines[idx].totals = record.totals
                }
            case .unsupported:
                next.peerLedgers.removeValue(forKey: peer.id)
                if let idx = next.fleetLedgerMachines.firstIndex(where: { $0.id == peer.id }) {
                    next.fleetLedgerMachines[idx].status = .unsupported
                    next.fleetLedgerMachines[idx].totals = nil
                } else {
                    next.fleetLedgerMachines.append(UsageMachineLedgerRow(id: peer.id, name: peer.name, status: .unsupported))
                }
            case .unreachable:
                next.peerLedgers.removeValue(forKey: peer.id)
                if let idx = next.fleetLedgerMachines.firstIndex(where: { $0.id == peer.id }) {
                    next.fleetLedgerMachines[idx].status = .offline
                    next.fleetLedgerMachines[idx].totals = nil
                } else {
                    next.fleetLedgerMachines.append(UsageMachineLedgerRow(id: peer.id, name: peer.name, status: .offline))
                }
            case .failed:
                if next.peerLedgers[peer.id] == nil {
                    next.fleetLedgerStatus = .failed
                }
            }
            self.snapshot = next
        }
    }

    /// Selecting a range loads that window, like RN's windowSelection feeding useUsage. Cancels any superseded
    /// range or peer load task before starting the next. The returned task lets a caller await the load; views ignore it.
    @discardableResult
    public func selectRange(_ range: UsageRange) -> Task<Void, Never>? {
        self.range = range
        selectedDayKey = nil
        now = clock()
        rangeReloadTask?.cancel()
        rangeReloadTask = nil
        peerReloadTask?.cancel()
        peerReloadTask = nil
        activeRangeReloadToken = nil
        guard let service else { return nil }
        nextRangeReloadToken &+= 1
        let token = nextRangeReloadToken
        activeRangeReloadToken = token
        let task = Task { [weak self] in
            guard let self, !Task.isCancelled, self.activeRangeReloadToken == token else { return }
            defer {
                if self.activeRangeReloadToken == token {
                    self.rangeReloadTask = nil
                    self.activeRangeReloadToken = nil
                }
            }
            await self.reload(service, refreshing: false)
        }
        rangeReloadTask = task
        return task
    }

    /// Cancels any in-flight range or peer reload task (e.g. when the Usage screen disappears).
    public func cancelPendingLoad() {
        seriesTask?.cancel()
        rangeReloadTask?.cancel()
        rangeReloadTask = nil
        peerReloadTask?.cancel()
        peerReloadTask = nil
        activeRangeReloadToken = nil
    }

    /// The clock now, for limits: freshness and countdowns follow the minute (RN useNowMinuteMs), while the
    /// usage window keeps the time it was chosen.
    public var currentTime: Date { clock() }

    /// Remaining's pooled accounts, judged fresh against the current time.
    public var limitAccounts: [UsageLimitAccount] { pooledUsageAccounts(selectedEnvironments, now: currentTime) }

    public func selectMetric(_ metric: UsageChartMetric) {
        self.metric = metric
        selectedDayKey = nil
    }

    public func selectChartKind(_ kind: UsageChartKind) {
        if kind == .heatmap {
            longRangeView = .heatmap
            return
        }
        chartKind = kind
        if heatmapRangeOf(range) != nil {
            longRangeView = .chart
        }
    }

    /// `UsageDailyChart.tsx:179`. A second tap on the same day clears it.
    public func tapDay(_ key: String) {
        selectedDayKey = selectedDayKey == key ? nil : key
    }

    public func toggleEnvironment(_ id: String) {
        let scoped = scopeIsFleet || selectedPeer != nil
        peerReloadTask?.cancel()
        peerReloadTask = nil
        selectedPeer = nil
        scopeIsFleet = false
        if !snapshot.peers.isEmpty && (selectedEnvironmentIDs == nil || scoped || selectedEnvironmentIDs == [id]) {
            selectedEnvironmentIDs = [id]
            return
        }
        selectedEnvironmentIDs = toggleUsageEnvironment(
            selected: selectedEnvironmentIDs,
            environments: snapshot.environments.map(\.id),
            toggledId: id
        )
    }

    public func selectAllEnvironments() {
        peerReloadTask?.cancel()
        peerReloadTask = nil
        selectedPeer = nil
        scopeIsFleet = false
        selectedEnvironmentIDs = nil
    }

    public func selectAllMachines() {
        peerReloadTask?.cancel()
        peerReloadTask = nil
        selectedPeer = nil
        scopeIsFleet = true
        selectedEnvironmentIDs = nil
    }

    public func environmentIsOn(_ id: String) -> Bool {
        if scopeIsFleet || selectedPeer != nil { return false }
        if selectedEnvironmentIDs == nil { return true }
        return selectedEnvironmentIDs?.contains(id) == true
    }

    public func loadIfNeeded() async {
        guard let service, !isLoading, rangeReloadTask == nil, loadError == nil, snapshot.environments.isEmpty else { return }
        await reload(service, refreshing: false)
    }

    public func refresh() async {
        guard let service else { return }
        rangeReloadTask?.cancel()
        rangeReloadTask = nil
        peerReloadTask?.cancel()
        peerReloadTask = nil
        activeRangeReloadToken = nil
        now = clock()
        await reload(service, refreshing: true, checksLimits: tab == .limits)
    }

    public func dismissResetCreditStatus() {
        resetCreditResult = nil
        resetCreditStatus = nil
        resetCreditIsError = false
    }

    public func redeemResetCredit(
        accountID: String,
        environmentID: String? = nil,
        creditID: String? = nil,
        locale: Locale? = nil
    ) async {
        guard let service, resettingAccountID == nil else { return }
        resettingAccountID = accountID
        resetCreditResult = nil
        resetCreditStatus = nil
        resetCreditIsError = false
        let previousSnapshot = snapshot
        let generationBefore = reloadGeneration
        applyOptimisticCreditDecrement(accountID: accountID, environmentID: environmentID, creditID: creditID)
        defer { resettingAccountID = nil }
        do {
            let result = try await service.consumeResetCredit(
                accountID: accountID,
                environmentID: environmentID,
                creditID: creditID
            )
            resetCreditResult = result
            resetCreditStatus = UsageFormatting.resetCreditFeedback(result, locale: locale)
            resetCreditIsError = result.outcome != .reset
            if result.outcome == .reset {
                await reload(service, refreshing: true)
            } else if reloadGeneration == generationBefore {
                snapshot = previousSnapshot
            }
        } catch {
            if reloadGeneration == generationBefore {
                snapshot = previousSnapshot
            }
            resetCreditStatus = error.localizedDescription
            resetCreditIsError = true
        }
    }

    private func applyOptimisticCreditDecrement(
        accountID: String,
        environmentID: String?,
        creditID: String?
    ) {
        var next = snapshot
        var mutated = false
        for envIdx in next.environments.indices {
            if let environmentID, !environmentID.isEmpty, next.environments[envIdx].id != environmentID {
                continue
            }
            for accIdx in next.environments[envIdx].limits.indices {
                let limit = next.environments[envIdx].limits[accIdx]
                let matches = limit.id == accountID || limit.resetCredits?.providerInstanceID == accountID
                guard matches, var credits = limit.resetCredits, credits.availableCount > 0 else { continue }
                credits.availableCount = max(0, credits.availableCount - 1)
                if let creditID, !creditID.isEmpty {
                    credits.options = credits.options.map { opt in
                        guard opt.creditID == creditID else { return opt }
                        var copy = opt
                        copy.availableCount = max(0, copy.availableCount - 1)
                        return copy
                    }
                }
                next.environments[envIdx].limits[accIdx].resetCredits = credits
                mutated = true
            }
        }
        if mutated {
            snapshot = next
        }
    }

    /// `checksLimits` first asks the shown computers to check their providers, so the read that follows has new limits.
    private func reload(_ service: any UsageServiceProtocol, refreshing: Bool, checksLimits: Bool = false) async {
        guard !Task.isCancelled else { return }
        reloadGeneration += 1
        let generation = reloadGeneration
        if refreshing {
            isRefreshing = true
        } else {
            isLoading = true
        }
        do {
            if checksLimits {
                let targets = selectedEnvironments.filter(\.connected).map { UsageLimitsRefreshTarget(id: $0.id, label: $0.label) }
                let failed = try await service.refreshLimits(on: targets)
                if generation == reloadGeneration { limitsRefreshFailedIDs = limitsRefreshFailedIDs.subtracting(targets.map(\.id)).union(failed) }
            }
            let result = try await service.loadUsage(window: window, forceRefresh: refreshing)
            // The new numbers and the new chart appear together.
            let input = seriesInput(of: result)
            let byMetric = await input.projectInBackground()
            guard !Task.isCancelled, generation == reloadGeneration else {
                if generation == reloadGeneration {
                    isLoading = false
                    isRefreshing = false
                }
                return
            }
            // Another choice made meanwhile asks for its own numbers when the snapshot changes.
            if input == seriesInput(of: result) { series = (input, byMetric) }
            snapshot = result
            loadError = nil
            // P0-6: Re-fetch selected peer's full scoped ledger for the new window/refresh.
            if selectedPeer != nil {
                loadSelectedPeerIfNeeded(forceRefresh: refreshing)
            }
        } catch is CancellationError {
            if generation == reloadGeneration {
                isLoading = false
                isRefreshing = false
            }
            return
        } catch {
            if Task.isCancelled {
                if generation == reloadGeneration {
                    isLoading = false
                    isRefreshing = false
                }
                return
            }
            guard generation == reloadGeneration else { return }
            loadError = error.localizedDescription
        }
        isLoading = false
        isRefreshing = false
    }
}
