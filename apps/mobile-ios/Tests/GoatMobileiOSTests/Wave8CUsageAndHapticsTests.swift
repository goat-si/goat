import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
private final class RecordingHapticDriver: GoatHapticFeedbackDriver {
    var preparedEvents: [GoatHapticEvent] = []
    var triggeredEvents: [GoatHapticEvent] = []

    func prepare(for event: GoatHapticEvent) {
        preparedEvents.append(event)
    }

    func trigger(_ event: GoatHapticEvent) {
        triggeredEvents.append(event)
    }
}

private actor ControlledUsageService: UsageServiceProtocol {
    enum Mode: Sendable {
        case immediate(Result<UsageSnapshot, any Error>)
        case gated
    }

    private var responses: [UsageRange: Mode] = [:]
    private var pendingContinuations: [UsageRange: [CheckedContinuation<UsageSnapshot, any Error>]] = [:]
    private var gatedWaiters: [UsageRange: [CheckedContinuation<Void, Never>]] = [:]
    private(set) var requestedRanges: [UsageRange] = []

    func setMode(_ mode: Mode, for range: UsageRange) {
        responses[range] = mode
    }

    func waitUntilGated(_ range: UsageRange) async {
        if let queue = pendingContinuations[range], !queue.isEmpty {
            return
        }
        await withCheckedContinuation { continuation in
            gatedWaiters[range, default: []].append(continuation)
        }
    }

    func resolveGated(_ range: UsageRange, with result: Result<UsageSnapshot, any Error>) {
        guard var queue = pendingContinuations[range], !queue.isEmpty else { return }
        let continuation = queue.removeFirst()
        pendingContinuations[range] = queue
        switch result {
        case .success(let snapshot):
            continuation.resume(returning: snapshot)
        case .failure(let error):
            continuation.resume(throwing: error)
        }
    }

    func loadUsage(range: UsageRange) async throws -> UsageSnapshot {
        requestedRanges.append(range)
        switch responses[range] ?? .immediate(.success(UsageSnapshot.empty(range: range))) {
        case .immediate(let result):
            return try result.get()
        case .gated:
            return try await withCheckedThrowingContinuation { continuation in
                pendingContinuations[range, default: []].append(continuation)
                if let waiters = gatedWaiters.removeValue(forKey: range) {
                    for waiter in waiters {
                        waiter.resume()
                    }
                }
            }
        }
    }
}

private struct MockUsageFailure: LocalizedError, Sendable {
    let message: String
    var errorDescription: String? { message }
}

final class Wave8CUsageAndHapticsTests: XCTestCase {
    // MARK: - Helpers

    private func makePopulatedSnapshot(
        range: UsageRange = .sevenDays,
        machineCount: Int = 20,
        fleetStatus: UsageFleetLedgerStatus = .silent
    ) -> UsageSnapshot {
        let daily = [
            UsageDailyPoint(id: "2026-12-13", dayKey: "2026-12-13", shortLabel: "Dec 13", totalTokens: 420_000, estimatedCostUsd: 2.10, activeSessions: 3),
            UsageDailyPoint(id: "2026-12-14", dayKey: "2026-12-14", shortLabel: "Dec 14", totalTokens: 1_250_000, estimatedCostUsd: 6.40, activeSessions: 7),
            UsageDailyPoint(id: "2026-12-15", dayKey: "2026-12-15", shortLabel: "Dec 15", totalTokens: 830_000, estimatedCostUsd: 4.15, activeSessions: 5),
        ]
        let models = [
            UsageModelBreakdownItem(id: "claude-opus-4-6", modelName: "Claude Opus 4.6", providerLabel: "Anthropic", totalTokens: 1_500_000, estimatedCostUsd: 8.20, sessionCount: 9),
            UsageModelBreakdownItem(id: "gpt-6-3-astra", modelName: "GPT-6.3 Astra", providerLabel: "OpenAI", totalTokens: 1_000_000, estimatedCostUsd: 4.45, sessionCount: 6),
        ]
        let machines = (1...machineCount).map { index in
            UsageMachineBreakdownItem(
                id: "node-\(index)",
                name: "Builder \(index)",
                totalTokens: index * 100_000,
                estimatedCostUsd: Double(index) * 0.55,
                activeSessions: index,
                status: index == machineCount ? .unreachable : .reporting
            )
        }
        return UsageSnapshot(
            range: range,
            overview: UsageOverviewSummary(
                totalTokens: 2_500_000,
                estimatedCostUsd: 12.65,
                cachedInputTokens: 1_500_000,
                uncachedInputTokens: 500_000,
                outputTokens: 500_000,
                activeSessions: 15
            ),
            daily: daily,
            models: models,
            machines: machines,
            omittedMachineCount: 2,
            fleetStatus: fleetStatus
        )
    }

    // MARK: - PHIL-07 Section Order

    @MainActor
    func testPhil07SectionOrderPlacesOverviewChartModelsBeforeTwentyMachineFleetList() async {
        let service = ControlledUsageService()
        let populated = makePopulatedSnapshot(range: .sevenDays, machineCount: 20)
        await service.setMode(.immediate(.success(populated)), for: .sevenDays)

        let driver = RecordingHapticDriver()
        let haptics = GoatHaptics(driver: driver, reduceMotionProvider: { false })
        let vm = UsageViewModel(service: service, haptics: haptics)

        await vm.load()

        XCTAssertEqual(vm.visibleSections, [.overview, .dailyChart, .models, .byMachine])
        XCTAssertEqual(vm.visibleSections.first, .overview)
        XCTAssertEqual(vm.visibleSections.last, .byMachine)
        XCTAssertEqual(vm.sortedMachines.count, 20)
        // Reporting machines sort descending by metric before non-reporting exceptions.
        XCTAssertEqual(vm.sortedMachines.first?.id, "node-19")
        XCTAssertEqual(vm.sortedMachines.last?.status, .unreachable)
    }

    @MainActor
    func testVisibleSectionsOmitsByMachineWhenNoFleetMachinesPresent() async {
        let service = ControlledUsageService()
        let localOnly = UsageSnapshot(
            range: .sevenDays,
            overview: UsageOverviewSummary(
                totalTokens: 500_000,
                estimatedCostUsd: 2.50,
                cachedInputTokens: 300_000,
                uncachedInputTokens: 100_000,
                outputTokens: 100_000,
                activeSessions: 4
            ),
            daily: [
                UsageDailyPoint(id: "2026-12-18", dayKey: "2026-12-18", shortLabel: "Dec 18", totalTokens: 500_000, estimatedCostUsd: 2.50, activeSessions: 4),
            ],
            models: [
                UsageModelBreakdownItem(id: "gemini-4-neon", modelName: "Gemini 4 Neon", providerLabel: "Google", totalTokens: 500_000, estimatedCostUsd: 2.50, sessionCount: 4),
            ],
            machines: [],
            omittedMachineCount: 0,
            fleetStatus: .silent
        )
        await service.setMode(.immediate(.success(localOnly)), for: .sevenDays)

        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: RecordingHapticDriver(), reduceMotionProvider: { false }))
        await vm.load()

        XCTAssertEqual(vm.visibleSections, [.overview, .dailyChart, .models])
        XCTAssertFalse(vm.showsFleetStatusBar, "PHIL-02: silent fleet status should not render extra chrome")
    }

    // MARK: - Fleet Status Visibility on Empty Ledger (RN #6339 Parity)

    @MainActor
    func testFleetStatusBarRemainsVisibleWhenLocalLedgerIsEmpty() async {
        let statuses: [UsageFleetLedgerStatus] = [
            .reading(hostLabel: "Mac Studio"),
            .unsupported(hostLabel: "Mac mini"),
            .failed(message: "Peer relay timed out"),
        ]

        for status in statuses {
            let service = ControlledUsageService()
            let emptySnapshot = UsageSnapshot.empty(range: .sevenDays, fleetStatus: status)
            await service.setMode(.immediate(.success(emptySnapshot)), for: .sevenDays)

            let vm = UsageViewModel(
                service: service,
                haptics: GoatHaptics(driver: RecordingHapticDriver(), reduceMotionProvider: { false })
            )
            await vm.load()

            XCTAssertTrue(vm.snapshot?.isLedgerEmpty == true)
            XCTAssertTrue(vm.showsFleetStatusBar, "Fleet status \(status) must remain visible on empty ledger")
            XCTAssertNotNil(vm.fleetStatus.statusText)
            XCTAssertFalse(vm.fleetStatus.statusText?.isEmpty ?? true)
            XCTAssertEqual(vm.visibleSections, [.overview])
            XCTAssertEqual(vm.snapshot?.overview, .zero)
        }
    }

    // MARK: - Range Switching & Stale-Response Cancellation

    @MainActor
    func testRangeSwitchCancelsAndDiscardsStaleSlowResponse() async {
        let service = ControlledUsageService()
        let sevenDayStale = makePopulatedSnapshot(range: .sevenDays, machineCount: 2)
        let thirtyDayFresh = makePopulatedSnapshot(range: .thirtyDays, machineCount: 5)

        await service.setMode(.gated, for: .sevenDays)
        await service.setMode(.immediate(.success(thirtyDayFresh)), for: .thirtyDays)

        let driver = RecordingHapticDriver()
        let haptics = GoatHaptics(driver: driver, reduceMotionProvider: { false })
        let vm = UsageViewModel(service: service, haptics: haptics)

        // Start slow 7d load.
        let slowTask = Task { await vm.load() }
        await service.waitUntilGated(.sevenDays)

        // Switch to 30d while 7d is still in flight.
        await vm.selectRange(.thirtyDays)

        XCTAssertEqual(vm.selectedRange, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.range, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.machines.count, 5)
        XCTAssertEqual(driver.triggeredEvents, [.selectionTick])

        // Now complete the stale 7d response (must be ignored!).
        await service.resolveGated(.sevenDays, with: .success(sevenDayStale))
        await slowTask.value

        XCTAssertEqual(vm.selectedRange, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.range, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.machines.count, 5)
        XCTAssertFalse(vm.isRefreshing)

        // Selecting the already active range is a no-op with no extra haptic.
        await vm.selectRange(.thirtyDays)
        XCTAssertEqual(driver.triggeredEvents, [.selectionTick])
    }

    @MainActor
    func testStaleFailureDoesNotClobberNewerLoadedRangeOrFireErrorHaptic() async {
        let service = ControlledUsageService()
        let allSnapshot = makePopulatedSnapshot(range: .all, machineCount: 3)

        await service.setMode(.gated, for: .sevenDays)
        await service.setMode(.immediate(.success(allSnapshot)), for: .all)

        let driver = RecordingHapticDriver()
        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: driver, reduceMotionProvider: { false }))

        let staleTask = Task { await vm.load() }
        await service.waitUntilGated(.sevenDays)

        await vm.selectRange(.all)
        XCTAssertEqual(vm.snapshot?.range, .all)

        await service.resolveGated(.sevenDays, with: .failure(MockUsageFailure(message: "Stale timeout")))
        await staleTask.value

        XCTAssertEqual(vm.snapshot?.range, .all)
        XCTAssertEqual(driver.triggeredEvents, [.selectionTick])
    }

    @MainActor
    func testFailureTriggersErrorHapticAndRetryRecovers() async {
        let service = ControlledUsageService()
        await service.setMode(.immediate(.failure(MockUsageFailure(message: "Host unreachable"))), for: .sevenDays)

        let driver = RecordingHapticDriver()
        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: driver, reduceMotionProvider: { false }))

        await vm.load()
        XCTAssertEqual(vm.loadState, .failed("Host unreachable"))
        XCTAssertEqual(driver.triggeredEvents, [.errorNotice])

        let recovered = makePopulatedSnapshot(range: .sevenDays, machineCount: 1)
        await service.setMode(.immediate(.success(recovered)), for: .sevenDays)

        await vm.retry()
        XCTAssertEqual(vm.loadState, .loaded(recovered))
        XCTAssertEqual(driver.triggeredEvents, [.errorNotice, .tactileStep])
    }

    @MainActor
    func testQueuedCancelledBackgroundRangeSwitchDoesNotHijackRetryGeneration() async {
        let service = ControlledUsageService()
        let sevenDayInitial = makePopulatedSnapshot(range: .sevenDays, machineCount: 2)
        let thirtyDayRetried = makePopulatedSnapshot(range: .thirtyDays, machineCount: 6)

        await service.setMode(.immediate(.success(sevenDayInitial)), for: .sevenDays)
        await service.setMode(.immediate(.success(thirtyDayRetried)), for: .thirtyDays)

        let driver = RecordingHapticDriver()
        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: driver, reduceMotionProvider: { false }))

        await vm.load()
        XCTAssertEqual(vm.snapshot?.range, .sevenDays)

        // Enqueue background 30d load, then immediately trigger retry before the queued Task executes.
        vm.selectRangeInBackground(.thirtyDays)
        await vm.retry()
        // Yield so any cancelled queued Task body has a chance to run on MainActor.
        await Task.yield()
        await Task.yield()

        XCTAssertEqual(vm.selectedRange, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.range, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.machines.count, 6)
        XCTAssertFalse(vm.isRefreshing, "Cancelled queued task must never orphan retry or leave isRefreshing stuck true")
    }

    @MainActor
    func testCancelledInitialLoadResetsToIdleSoReturnReloads() async {
        let service = ControlledUsageService()
        await service.setMode(.gated, for: .sevenDays)

        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: RecordingHapticDriver(), reduceMotionProvider: { false }))
        let initialTask = Task { await vm.load() }
        await service.waitUntilGated(.sevenDays)
        XCTAssertEqual(vm.loadState, .loading)

        // Simulate view disappearing before initial load finishes.
        vm.cancelPendingLoads()
        XCTAssertEqual(vm.loadState, .idle, "Cancelled initial load must return to .idle so returning to the screen reloads")
        XCTAssertFalse(vm.isRefreshing)

        // Release the cancelled request; state must stay .idle.
        let lateSnapshot = makePopulatedSnapshot(range: .sevenDays, machineCount: 2)
        await service.resolveGated(.sevenDays, with: .success(lateSnapshot))
        await initialTask.value
        XCTAssertEqual(vm.loadState, .idle)

        // Returning to the screen loads cleanly.
        await service.setMode(.immediate(.success(lateSnapshot)), for: .sevenDays)
        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded(lateSnapshot))
    }

    @MainActor
    func testCancelledRangeSwitchRestoresDisplayedSnapshotRangeAndAllowsReselect() async {
        let service = ControlledUsageService()
        let sevenDay = makePopulatedSnapshot(range: .sevenDays, machineCount: 2)
        let thirtyDay = makePopulatedSnapshot(range: .thirtyDays, machineCount: 4)

        await service.setMode(.immediate(.success(sevenDay)), for: .sevenDays)
        await service.setMode(.gated, for: .thirtyDays)

        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: RecordingHapticDriver(), reduceMotionProvider: { false }))
        await vm.load()
        XCTAssertEqual(vm.selectedRange, .sevenDays)

        // Start switching to 30d in background, then cancel before it completes.
        vm.selectRangeInBackground(.thirtyDays)
        await service.waitUntilGated(.thirtyDays)
        XCTAssertTrue(vm.isRefreshing)
        XCTAssertEqual(vm.selectedRange, .thirtyDays)

        vm.cancelPendingLoads()
        XCTAssertFalse(vm.isRefreshing)
        XCTAssertEqual(vm.selectedRange, .sevenDays, "Cancelled range switch must restore selectedRange to the displayed snapshot")
        XCTAssertEqual(vm.snapshot?.range, .sevenDays)

        // Release gated 30d response (stale) and verify reselecting 30d works cleanly.
        await service.resolveGated(.thirtyDays, with: .success(thirtyDay))
        await service.setMode(.immediate(.success(thirtyDay)), for: .thirtyDays)

        await vm.selectRange(.thirtyDays)
        XCTAssertEqual(vm.selectedRange, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.range, .thirtyDays)
        XCTAssertEqual(vm.snapshot?.machines.count, 4)
    }

    @MainActor
    func testLargeTokenCountsDoNotOverflowCacheRatioOrModelShare() async {
        let summary = UsageOverviewSummary(
            totalTokens: Int.max,
            estimatedCostUsd: 1000.0,
            cachedInputTokens: Int.max - 10,
            uncachedInputTokens: Int.max - 10,
            outputTokens: 0,
            activeSessions: 1
        )
        XCTAssertEqual(summary.observedInputTokens, Int.max)
        XCTAssertEqual(summary.cacheHitRatio, 0.5, accuracy: 0.0001)

        let service = ControlledUsageService()
        let hugeModels = [
            UsageModelBreakdownItem(id: "m1", modelName: "Model A", providerLabel: "Anthropic", totalTokens: Int.max / 2 + 100, estimatedCostUsd: 500, sessionCount: 1),
            UsageModelBreakdownItem(id: "m2", modelName: "Model B", providerLabel: "OpenAI", totalTokens: Int.max / 2 + 100, estimatedCostUsd: 500, sessionCount: 1),
        ]
        let hugeSnapshot = UsageSnapshot(
            range: .all,
            overview: summary,
            daily: [],
            models: hugeModels,
            machines: [],
            omittedMachineCount: 0,
            fleetStatus: .silent
        )
        await service.setMode(.immediate(.success(hugeSnapshot)), for: .all)

        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: RecordingHapticDriver(), reduceMotionProvider: { false }), initialRange: .all)
        await vm.load()
        XCTAssertEqual(vm.modelShare(for: hugeModels[0]), 0.5, accuracy: 0.0001)
        XCTAssertEqual(vm.modelShare(for: hugeModels[1]), 0.5, accuracy: 0.0001)
    }

    // MARK: - Zero-Cost, Cache-Ratio & Formatting Math Edge Cases

    func testZeroCostNegativeAndNonFiniteMathEdgeCases() {
        let zeroSummary = UsageOverviewSummary.zero
        XCTAssertEqual(zeroSummary.observedInputTokens, 0)
        XCTAssertEqual(zeroSummary.cacheHitRatio, 0.0)
        XCTAssertFalse(zeroSummary.cacheHitRatio.isNaN)
        XCTAssertTrue(zeroSummary.isEmpty)

        let fullCache = UsageOverviewSummary(
            totalTokens: 1_000,
            estimatedCostUsd: 0.0,
            cachedInputTokens: 1_000,
            uncachedInputTokens: 0,
            outputTokens: 0,
            activeSessions: 1
        )
        XCTAssertEqual(fullCache.cacheHitRatio, 1.0, accuracy: 0.0001)
        XCTAssertEqual(UsageFormatting.formatPercent(fullCache.cacheHitRatio), "100%")
        XCTAssertEqual(UsageFormatting.formatUsd(fullCache.safeEstimatedCostUsd), "$0.00")

        let hostileSummary = UsageOverviewSummary(
            totalTokens: -42,
            estimatedCostUsd: .nan,
            cachedInputTokens: -10,
            uncachedInputTokens: -5,
            outputTokens: -1,
            activeSessions: -3
        )
        XCTAssertEqual(hostileSummary.safeTotalTokens, 0)
        XCTAssertEqual(hostileSummary.safeEstimatedCostUsd, 0.0)
        XCTAssertEqual(hostileSummary.safeActiveSessions, 0)
        XCTAssertEqual(hostileSummary.cacheHitRatio, 0.0)
        XCTAssertFalse(hostileSummary.cacheHitRatio.isNaN)

        let infiniteCost = UsageOverviewSummary(
            totalTokens: 100,
            estimatedCostUsd: .infinity,
            cachedInputTokens: 750,
            uncachedInputTokens: 250,
            outputTokens: 50,
            activeSessions: 2
        )
        XCTAssertEqual(infiniteCost.safeEstimatedCostUsd, 0.0)
        XCTAssertEqual(infiniteCost.cacheHitRatio, 0.75, accuracy: 0.0001)

        // Formatting edge cases
        XCTAssertEqual(UsageFormatting.formatTokens(-10), "0")
        XCTAssertEqual(UsageFormatting.formatTokens(0), "0")
        XCTAssertEqual(UsageFormatting.formatTokens(999), "999")
        XCTAssertEqual(UsageFormatting.formatTokens(1_500), "1.5K")
        XCTAssertEqual(UsageFormatting.formatTokens(4_500_000), "4.50M")
        XCTAssertEqual(UsageFormatting.formatTokens(1_250_000_000), "1.25B")

        XCTAssertEqual(UsageFormatting.formatUsd(.nan), "$0.00")
        XCTAssertEqual(UsageFormatting.formatUsd(-1.0), "$0.00")
        XCTAssertEqual(UsageFormatting.formatUsd(0.0), "$0.00")
        XCTAssertEqual(UsageFormatting.formatUsd(0.003), "<$0.01")
        XCTAssertEqual(UsageFormatting.formatUsd(12.65), "$12.65")

        XCTAssertEqual(UsageFormatting.formatPercent(.nan), "0%")
        XCTAssertEqual(UsageFormatting.formatPercent(-0.2), "0%")
        XCTAssertEqual(UsageFormatting.formatPercent(0.0), "0%")
        XCTAssertEqual(UsageFormatting.formatPercent(0.002), "<1%")
        XCTAssertEqual(UsageFormatting.formatPercent(0.754), "75%")
        XCTAssertEqual(UsageFormatting.formatPercent(1.5), "100%")
    }

    @MainActor
    func testChartBarRatiosHandleAllZeroAndScrubbingDeduplicatesHapticTicks() async {
        let service = ControlledUsageService()
        let zeroDaily = UsageSnapshot(
            range: .sevenDays,
            overview: .zero,
            daily: [
                UsageDailyPoint(id: "d1", dayKey: "2026-12-16", shortLabel: "Dec 16", totalTokens: 0, estimatedCostUsd: 0, activeSessions: 0),
                UsageDailyPoint(id: "d2", dayKey: "2026-12-17", shortLabel: "Dec 17", totalTokens: 0, estimatedCostUsd: 0, activeSessions: 0),
            ],
            models: [],
            machines: [],
            omittedMachineCount: 0,
            fleetStatus: .silent
        )
        await service.setMode(.immediate(.success(zeroDaily)), for: .sevenDays)

        let driver = RecordingHapticDriver()
        let vm = UsageViewModel(service: service, haptics: GoatHaptics(driver: driver, reduceMotionProvider: { false }))
        await vm.load()

        XCTAssertEqual(vm.normalizedDailyRatios, [0.0, 0.0])
        XCTAssertFalse(vm.normalizedDailyRatios.contains(where: \.isNaN))

        vm.selectDailyBar(at: 0)
        vm.selectDailyBar(at: 0) // same index should not re-trigger haptic
        vm.selectDailyBar(at: 1)
        vm.selectDailyBar(at: 99) // out of bounds clears safely without haptic
        XCTAssertEqual(driver.triggeredEvents, [.selectionTick, .selectionTick])
        XCTAssertNil(vm.selectedDayIndex)
    }

    // MARK: - GoatHaptics Driver Dispatch, Mute Toggle & Reduce Motion

    @MainActor
    func testGoatHapticsDispatchesAllSemanticEventsAndHonorsMuteAndReduceMotion() {
        @MainActor
        final class ReduceMotionFlag {
            var isEnabled = false
        }

        let driver = RecordingHapticDriver()
        let reduceMotion = ReduceMotionFlag()
        let haptics = GoatHaptics(
            driver: driver,
            isEnabled: true,
            respectsReduceMotion: true,
            reduceMotionProvider: { reduceMotion.isEnabled }
        )

        haptics.prepare(.selectionTick)
        haptics.selectionTick()
        haptics.tactileStep()
        haptics.confirmAction()
        haptics.destructiveWarning()
        haptics.errorNotice()

        XCTAssertEqual(driver.preparedEvents, [.selectionTick])
        XCTAssertEqual(
            driver.triggeredEvents,
            [.selectionTick, .tactileStep, .confirmAction, .destructiveWarning, .errorNotice]
        )

        // Mute toggle suppresses all events and prepare calls.
        haptics.isEnabled = false
        XCTAssertTrue(haptics.isMuted)
        XCTAssertTrue(haptics.isSuppressed)
        haptics.prepare(.tactileStep)
        haptics.selectionTick()
        haptics.tactileStep()
        haptics.confirmAction()
        haptics.destructiveWarning()
        haptics.errorNotice()
        XCTAssertEqual(driver.preparedEvents.count, 1)
        XCTAssertEqual(driver.triggeredEvents.count, 5)

        // Re-enable, then activate Reduce Motion -> suppressed while respectsReduceMotion is true.
        haptics.isMuted = false
        XCTAssertTrue(haptics.isEnabled)
        reduceMotion.isEnabled = true
        XCTAssertTrue(haptics.isSuppressed)
        haptics.confirmAction()
        XCTAssertEqual(driver.triggeredEvents.count, 5)

        // Opting out of Reduce Motion suppression allows dispatch again.
        haptics.respectsReduceMotion = false
        XCTAssertFalse(haptics.isSuppressed)
        haptics.confirmAction()
        XCTAssertEqual(driver.triggeredEvents.last, .confirmAction)
        XCTAssertEqual(driver.triggeredEvents.count, 6)
    }
}
