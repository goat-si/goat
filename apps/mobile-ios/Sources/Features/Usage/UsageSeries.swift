import Foundation

/// The numbers and the chart of the shown computers, from the shared core.
public struct UsageSeries: Decodable, Sendable, Equatable {
    var totals: UsageTotals
    var providers: [UsageShare<UsageProviderAmount>]
    var models: [UsageShare<UsageModelRow>]
    var activeDayCount: Int
    var activeHourCount: Int
    /// The columns are hours.
    var hourly: Bool
    var columns: [UsageChartColumn]
    var bands: [UsageChartBand]
    /// The top of the vertical scale.
    var scaleMax: Double
    var heatmap: UsageHeatmap?

    static let empty = UsageSeries(totals: .zero, providers: [], models: [], activeDayCount: 0, activeHourCount: 0,
                                   hourly: false, columns: [], bands: [], scaleMax: 0)
}

/// The computers whose numbers count.
func countedUsage(_ environments: [UsageEnvironmentRecord]) -> [UsageEnvironmentRecord] {
    environments.filter { $0.canReadDiagnostics && $0.contractMismatch == nil }
}

extension UsageTotals {
    /// Adds cost by type and by speed. No host sends them, only the demo has them.
    mutating func addCostSplits(of sources: [UsageEnvironmentRecord]) {
        let categories = sources.compactMap(\.totals.categoryCost).reduce(UsageCategoryCost()) { result, value in
            UsageCategoryCost(input: result.input + value.input, cacheRead: result.cacheRead + value.cacheRead,
                              cacheWrite: result.cacheWrite + value.cacheWrite, output: result.output + value.output)
        }
        categoryCost = UsageCategoryCost(
            input: categories.input, cacheRead: categories.cacheRead, cacheWrite: categories.cacheWrite,
            output: categories.output,
            unsplit: max(0, costUsd - categories.input - categories.cacheRead - categories.cacheWrite - categories.output)
        )
        let speeds = sources.compactMap(\.totals.speedCost).reduce(UsageSpeedCost()) { result, value in
            UsageSpeedCost(fast: result.fast + value.fast, ultrafast: result.ultrafast + value.ultrafast,
                           premium: result.premium + value.premium)
        }
        speedCost = UsageSpeedCost(standard: max(0, costUsd - speeds.fast - speeds.ultrafast),
                                   fast: speeds.fast, ultrafast: speeds.ultrafast, premium: speeds.premium)
    }
}

func makeTokensPhase(
    snapshot: UsageSnapshot,
    selected: [UsageEnvironmentRecord],
    isLoading: Bool,
    loadError: String?
) -> UsageTokensPhase {
    if let loadError, snapshot.environments.isEmpty {
        return .message(loadError)
    }
    if isLoading && snapshot.environments.isEmpty {
        return .loading(snapshot.readsThreads ? GoatL10n.sourceText("Reading threads…") : GoatL10n.sourceText("Scanning provider transcripts…"))
    }
    if selected.isEmpty {
        if snapshot.environments.isEmpty {
            return .message(GoatL10n.sourceText("Connect an environment to see usage."))
        }
        return .message(GoatL10n.sourceText("Select an environment to see usage."))
    }
    let blocked = selected.filter { !$0.canReadDiagnostics }
    if blocked.count == selected.count {
        return .diagnostics(blocked.map { environment in
            let prefix = blocked.count > 1 ? "\(environment.label): " : ""
            return prefix + (environment.error ?? "")
        })
    }
    return .content
}

func makeLimitsMessage(selected: [UsageEnvironmentRecord]) -> String? {
    let accounts = selected.flatMap(\.limits)
    guard accounts.isEmpty else { return nil }
    if selected.isEmpty {
        return GoatL10n.sourceText("Select an environment to see limits.")
    }
    return GoatL10n.sourceText("No provider on the selected environments reports subscription limits.")
}
