import Foundation

public struct UsageMergedSeries: Equatable {
    var totals: UsageTotals
    var providers: [UsageProviderAmount]
    var models: [UsageModelRow]
    var daily: [UsageBucket]
    var hourly: [UsageBucket]
    var activeDayCount: Int
    var activeHourCount: Int
}

func mergeUsage(_ environments: [UsageEnvironmentRecord]) -> UsageMergedSeries {
    var totals = UsageTotals.zero
    var providerMap: [UsageProviderKind: UsageProviderAmount] = [:]
    var modelMap: [String: UsageModelRow] = [:]
    var dailyMap: [String: UsageBucket] = [:]
    var hourlyMap: [String: UsageBucket] = [:]
    let sources = environments.filter { $0.canReadDiagnostics && $0.contractMismatch == nil }
    var weightedUnpriced = 0.0
    for environment in sources {
        totals.totalTokens += environment.totals.totalTokens
        totals.costUsd += environment.totals.costUsd
        totals.sessions += environment.totals.sessions
        totals.cachedInputTokens += environment.totals.cachedInputTokens
        totals.uncachedInputTokens += environment.totals.uncachedInputTokens
        totals.cacheCreationTokens += environment.totals.cacheCreationTokens
        totals.outputTokens += environment.totals.outputTokens
        totals.reasoningTokens += environment.totals.reasoningTokens
        totals.cacheSavingsUsd += environment.totals.cacheSavingsUsd
        totals.records += environment.totals.records
        weightedUnpriced += environment.totals.unpricedShare * Double(environment.totals.records)
        for amount in environment.providers {
            var current = providerMap[amount.provider] ?? UsageProviderAmount(provider: amount.provider, totalTokens: 0, costUsd: 0)
            current.totalTokens += amount.totalTokens
            current.costUsd += amount.costUsd
            providerMap[amount.provider] = current
        }
        for model in environment.models {
            var current = modelMap[model.id] ?? UsageModelRow(id: model.id, provider: model.provider, model: model.model, totalTokens: 0, costUsd: model.costUsd == nil ? nil : 0)
            current.totalTokens += model.totalTokens
            if let cost = model.costUsd {
                current.costUsd = (current.costUsd ?? 0) + cost
            }
            modelMap[model.id] = current
        }
        for bucket in environment.daily {
            dailyMap[bucket.key] = dailyMap[bucket.key].map { $0.adding(bucket) } ?? bucket
        }
        for bucket in environment.hourly {
            hourlyMap[bucket.key] = hourlyMap[bucket.key].map { $0.adding(bucket) } ?? bucket
        }
    }
    totals.unpricedShare = totals.records > 0
        ? weightedUnpriced / Double(totals.records)
        : 0
    let categories = sources.compactMap(\.totals.categoryCost).reduce(UsageCategoryCost()) { result, value in
        UsageCategoryCost(input: result.input + value.input, cacheRead: result.cacheRead + value.cacheRead,
                          cacheWrite: result.cacheWrite + value.cacheWrite, output: result.output + value.output)
    }
    totals.categoryCost = UsageCategoryCost(
        input: categories.input, cacheRead: categories.cacheRead, cacheWrite: categories.cacheWrite,
        output: categories.output,
        unsplit: max(0, totals.costUsd - categories.input - categories.cacheRead - categories.cacheWrite - categories.output)
    )
    let speeds = sources.compactMap(\.totals.speedCost).reduce(UsageSpeedCost()) { result, value in
        UsageSpeedCost(fast: result.fast + value.fast, ultrafast: result.ultrafast + value.ultrafast,
                       premium: result.premium + value.premium)
    }
    totals.speedCost = UsageSpeedCost(standard: max(0, totals.costUsd - speeds.fast - speeds.ultrafast),
                                      fast: speeds.fast, ultrafast: speeds.ultrafast, premium: speeds.premium)
    let daily = dailyMap.values.sorted { $0.key < $1.key }
    let hourly = hourlyMap.values.sorted { $0.key < $1.key }
    return UsageMergedSeries(
        totals: totals,
        providers: Array(providerMap.values),
        models: Array(modelMap.values),
        daily: daily,
        hourly: hourly,
        activeDayCount: daily.filter { $0.totalTokens > 0 }.count,
        activeHourCount: hourly.filter { $0.totalTokens > 0 }.count
    )
}

extension UsageBucket {
    func adding(_ next: UsageBucket) -> UsageBucket {
        var sum = self
        sum.totalTokens += next.totalTokens
        sum.costUsd += next.costUsd
        sum.sessions += next.sessions
        sum.byProvider = (byProvider + next.byProvider).summedByProvider()
        return sum
    }
}

extension [UsageProviderAmount] {
    /// One amount for each provider. A computer names a provider more than once when it has several accounts or names of it.
    func summedByProvider() -> [UsageProviderAmount] {
        var places: [UsageProviderKind: Int] = [:], sums: [UsageProviderAmount] = []
        for amount in self {
            if let place = places[amount.provider] {
                sums[place].totalTokens += amount.totalTokens
                sums[place].costUsd += amount.costUsd
            } else {
                places[amount.provider] = sums.count
                sums.append(amount)
            }
        }
        return sums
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

func providerRows(_ providers: [UsageProviderAmount], metric: UsageChartMetric) -> [UsageProviderAmount] {
    providers.sorted { lhs, rhs in
        let left = metric == .cost ? lhs.costUsd : Double(lhs.totalTokens)
        let right = metric == .cost ? rhs.costUsd : Double(rhs.totalTokens)
        if left != right { return left > right }
        return lhs.provider.label < rhs.provider.label
    }
}

func providerShare(_ amount: UsageProviderAmount, providers: [UsageProviderAmount], metric: UsageChartMetric) -> Double {
    let total = providers.reduce(0.0) { partial, row in
        partial + (metric == .cost ? row.costUsd : Double(row.totalTokens))
    }
    guard total > 0 else { return 0 }
    let value = metric == .cost ? amount.costUsd : Double(amount.totalTokens)
    return value / total
}
