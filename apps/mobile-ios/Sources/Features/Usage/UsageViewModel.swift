import Foundation
import Observation

/// Presentation ViewModel for the Native iOS Usage Tokens & Cost screen (`PHIL-07` Data Before Lists).
@Observable
@MainActor
public final class UsageViewModel {
    public let service: any UsageServiceProtocol
    public let haptics: GoatHaptics

    public private(set) var selectedRange: UsageRange
    public private(set) var chartMetric: UsageChartMetric = .tokens
    public private(set) var loadState: UsageLoadState = .idle
    public private(set) var isRefreshing: Bool = false
    public private(set) var selectedDayIndex: Int?
    public private(set) var selectedMachineID: String?

    private var loadGeneration: UInt64 = 0
    private var activeLoadTask: Task<Void, Never>?

    public init(
        service: any UsageServiceProtocol,
        haptics: GoatHaptics = .shared,
        initialRange: UsageRange = .sevenDays
    ) {
        self.service = service
        self.haptics = haptics
        self.selectedRange = initialRange
    }

    public var snapshot: UsageSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var fleetStatus: UsageFleetLedgerStatus {
        snapshot?.fleetStatus ?? .silent
    }

    public var showsFleetStatusBar: Bool {
        fleetStatus.isVisible
    }

    public var visibleSections: [UsageSectionKind] {
        snapshot?.visibleSections ?? []
    }

    public var selectedDailyPoint: UsageDailyPoint? {
        guard let daily = snapshot?.daily,
              let index = selectedDayIndex,
              daily.indices.contains(index) else {
            return nil
        }
        return daily[index]
    }

    /// Normalized `0.0 ... 1.0` bar heights for the active metric, guaranteed NaN-free even on all-zero data.
    public var normalizedDailyRatios: [Double] {
        guard let daily = snapshot?.daily, !daily.isEmpty else { return [] }
        let values = daily.map { $0.value(for: chartMetric) }
        guard let maxValue = values.max(), maxValue.isFinite, maxValue > 0 else {
            return Array(repeating: 0.0, count: daily.count)
        }
        return values.map { value in
            guard value.isFinite, value > 0 else { return 0.0 }
            return min(1.0, max(0.0, value / maxValue))
        }
    }

    public var sortedModels: [UsageModelBreakdownItem] {
        guard let models = snapshot?.models else { return [] }
        return models.sorted { lhs, rhs in
            let leftMetric: Double
            let rightMetric: Double
            switch chartMetric {
            case .tokens:
                leftMetric = Double(lhs.safeTotalTokens)
                rightMetric = Double(rhs.safeTotalTokens)
            case .cost:
                leftMetric = lhs.safeEstimatedCostUsd ?? -1.0
                rightMetric = rhs.safeEstimatedCostUsd ?? -1.0
            }
            if leftMetric != rightMetric {
                return leftMetric > rightMetric
            }
            if lhs.modelName != rhs.modelName {
                return lhs.modelName.localizedStandardCompare(rhs.modelName) == .orderedAscending
            }
            return lhs.id < rhs.id
        }
    }

    /// Reporting machines ranked descending by active metric, followed by unsupported/unreachable machines.
    public var sortedMachines: [UsageMachineBreakdownItem] {
        guard let machines = snapshot?.machines else { return [] }
        return machines.sorted { lhs, rhs in
            let lhsReporting = lhs.status == .reporting
            let rhsReporting = rhs.status == .reporting
            if lhsReporting != rhsReporting {
                return lhsReporting
            }
            if lhsReporting {
                let leftMetric = chartMetric == .tokens ? Double(lhs.safeTotalTokens) : lhs.safeEstimatedCostUsd
                let rightMetric = chartMetric == .tokens ? Double(rhs.safeTotalTokens) : rhs.safeEstimatedCostUsd
                if leftMetric != rightMetric {
                    return leftMetric > rightMetric
                }
            }
            if lhs.name != rhs.name {
                return lhs.name.localizedStandardCompare(rhs.name) == .orderedAscending
            }
            return lhs.id < rhs.id
        }
    }

    public func modelShare(for item: UsageModelBreakdownItem) -> Double {
        let models = sortedModels
        switch chartMetric {
        case .tokens:
            let total = models.reduce(0.0) { $0 + Double($1.safeTotalTokens) }
            guard total.isFinite, total > 0 else { return 0.0 }
            return min(1.0, max(0.0, Double(item.safeTotalTokens) / total))
        case .cost:
            guard let cost = item.safeEstimatedCostUsd else { return 0.0 }
            let total = models.reduce(0.0) { $0 + ($1.safeEstimatedCostUsd ?? 0.0) }
            guard total > 0, total.isFinite else { return 0.0 }
            return min(1.0, max(0.0, cost / total))
        }
    }

    public func load() async {
        activeLoadTask?.cancel()
        activeLoadTask = nil
        let generation = reserveLoadGeneration()
        await performLoad(generation: generation, targetRange: selectedRange)
    }

    public func selectRange(_ range: UsageRange) async {
        if range == selectedRange, !isRefreshing, snapshot?.range == range {
            return
        }
        activeLoadTask?.cancel()
        activeLoadTask = nil
        selectedRange = range
        selectedDayIndex = nil
        haptics.selectionTick()
        let generation = reserveLoadGeneration()
        await performLoad(generation: generation, targetRange: range)
    }

    public func selectRangeInBackground(_ range: UsageRange) {
        if range == selectedRange, !isRefreshing, snapshot?.range == range {
            return
        }
        activeLoadTask?.cancel()
        selectedRange = range
        selectedDayIndex = nil
        haptics.selectionTick()
        let generation = reserveLoadGeneration()
        if snapshot != nil {
            isRefreshing = true
        } else {
            loadState = .loading
        }
        activeLoadTask = Task { [weak self] in
            await self?.performLoad(generation: generation, targetRange: range)
        }
    }

    public func selectChartMetric(_ metric: UsageChartMetric) {
        guard metric != chartMetric else { return }
        chartMetric = metric
        haptics.selectionTick()
    }

    public func selectDailyBar(at index: Int?) {
        guard let index,
              let daily = snapshot?.daily,
              daily.indices.contains(index) else {
            selectedDayIndex = nil
            return
        }
        guard selectedDayIndex != index else { return }
        selectedDayIndex = index
        haptics.selectionTick()
    }

    public func selectMachine(id: String?) {
        guard selectedMachineID != id else { return }
        selectedMachineID = id
        if id != nil {
            haptics.tactileStep()
        }
    }

    public func retry() async {
        activeLoadTask?.cancel()
        activeLoadTask = nil
        haptics.tactileStep()
        let generation = reserveLoadGeneration()
        await performLoad(generation: generation, targetRange: selectedRange)
    }

    public func cancelPendingLoads() {
        loadGeneration &+= 1
        activeLoadTask?.cancel()
        activeLoadTask = nil
        reconcileCancelledLoad()
    }

    private func reserveLoadGeneration() -> UInt64 {
        loadGeneration &+= 1
        return loadGeneration
    }

    private func performLoad(generation: UInt64, targetRange: UsageRange) async {
        guard !Task.isCancelled, generation == loadGeneration else {
            if generation == loadGeneration {
                reconcileCancelledLoad()
            }
            return
        }

        if snapshot != nil {
            isRefreshing = true
        } else {
            loadState = .loading
        }

        do {
            let loaded = try await service.loadUsage(range: targetRange)
            guard !Task.isCancelled, generation == loadGeneration else {
                if generation == loadGeneration {
                    reconcileCancelledLoad()
                }
                return
            }
            isRefreshing = false
            selectedDayIndex = nil
            selectedRange = loaded.range
            loadState = .loaded(loaded)
        } catch {
            if error is CancellationError || Task.isCancelled {
                if generation == loadGeneration {
                    reconcileCancelledLoad()
                }
                return
            }
            guard generation == loadGeneration else { return }
            isRefreshing = false
            loadState = .failed(error.localizedDescription)
            haptics.errorNotice()
        }
    }

    private func reconcileCancelledLoad() {
        isRefreshing = false
        switch loadState {
        case .loading:
            loadState = .idle
        case .loaded(let snap):
            selectedRange = snap.range
        case .idle, .failed:
            break
        }
    }
}
