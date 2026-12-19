import Foundation

/// Selectable time window for the Usage Tokens & Cost surface.
public enum UsageRange: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case sevenDays = "7d"
    case thirtyDays = "30d"
    case all = "all"

    public var id: String { rawValue }

    public var shortLabel: String {
        switch self {
        case .sevenDays:
            return "7d"
        case .thirtyDays:
            return "30d"
        case .all:
            return "All"
        }
    }

    public var accessibilityLabel: String {
        switch self {
        case .sevenDays:
            return "Past 7 days"
        case .thirtyDays:
            return "Past 30 days"
        case .all:
            return "All time"
        }
    }
}

/// Active primary series for the daily chart and breakdown sorting.
public enum UsageChartMetric: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case tokens
    case cost

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .tokens:
            return "Tokens"
        case .cost:
            return "Cost"
        }
    }
}

/// Canonical `PHIL-07` section order: summaries and daily trend always precede variable-length lists.
public enum UsageSectionKind: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case overview
    case dailyChart
    case models
    case byMachine

    public var id: String { rawValue }

    public var accessibilityLabel: String {
        switch self {
        case .overview:
            return "Usage overview"
        case .dailyChart:
            return "Daily usage chart"
        case .models:
            return "Usage by model"
        case .byMachine:
            return "By machine"
        }
    }
}

/// Single-line fleet ledger qualification shown above numbers (and even on an empty local ledger, matching RN #6339).
public enum UsageFleetLedgerStatus: Sendable, Equatable, Hashable {
    /// Normal / local-only state; `PHIL-02` Default Is Silent renders no status banner.
    case silent
    case reading(hostLabel: String?)
    case unsupported(hostLabel: String?)
    case failed(message: String?)

    public var isVisible: Bool {
        switch self {
        case .silent:
            return false
        case .reading, .unsupported, .failed:
            return true
        }
    }

    public var isRetryable: Bool {
        if case .failed = self { return true }
        return false
    }

    public var statusText: String? {
        switch self {
        case .silent:
            return nil
        case .reading(let hostLabel):
            if let host = hostLabel?.trimmingCharacters(in: .whitespacesAndNewlines), !host.isEmpty {
                return "Reading other machines via \(host)…"
            }
            return "Reading other machines…"
        case .unsupported(let hostLabel):
            if let host = hostLabel?.trimmingCharacters(in: .whitespacesAndNewlines), !host.isEmpty {
                return "\(host) runs an older build that can't read other machines' usage."
            }
            return "The connected host runs an older build that can't read other machines' usage."
        case .failed(let message):
            if let custom = message?.trimmingCharacters(in: .whitespacesAndNewlines), !custom.isEmpty {
                return custom
            }
            return "Couldn't read other machines' usage."
        }
    }

    public var accessibilityIdentifier: String {
        switch self {
        case .silent:
            return "usage-fleet-status-silent"
        case .reading:
            return "usage-fleet-status-reading"
        case .unsupported:
            return "usage-fleet-status-unsupported"
        case .failed:
            return "usage-fleet-status-failed"
        }
    }
}

/// Single day's token and cost rollup for the interactive monochrome bar chart.
public struct UsageDailyPoint: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let dayKey: String
    public let shortLabel: String
    public let totalTokens: Int
    public let estimatedCostUsd: Double
    public let activeSessions: Int

    public init(
        id: String,
        dayKey: String,
        shortLabel: String,
        totalTokens: Int,
        estimatedCostUsd: Double,
        activeSessions: Int
    ) {
        self.id = id
        self.dayKey = dayKey
        self.shortLabel = shortLabel
        self.totalTokens = totalTokens
        self.estimatedCostUsd = estimatedCostUsd
        self.activeSessions = activeSessions
    }

    public var safeTotalTokens: Int {
        max(0, totalTokens)
    }

    public var safeEstimatedCostUsd: Double {
        (estimatedCostUsd.isFinite && estimatedCostUsd > 0) ? estimatedCostUsd : 0.0
    }

    public var safeActiveSessions: Int {
        max(0, activeSessions)
    }

    public func value(for metric: UsageChartMetric) -> Double {
        switch metric {
        case .tokens:
            return Double(safeTotalTokens)
        case .cost:
            return safeEstimatedCostUsd
        }
    }
}

/// Model-level usage summary row (`By model`).
public struct UsageModelBreakdownItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let modelName: String
    public let providerLabel: String
    public let totalTokens: Int
    /// `nil` indicates an unpriced model whose cost is excluded rather than fabricated.
    public let estimatedCostUsd: Double?
    public let sessionCount: Int

    public init(
        id: String,
        modelName: String,
        providerLabel: String,
        totalTokens: Int,
        estimatedCostUsd: Double?,
        sessionCount: Int
    ) {
        self.id = id
        self.modelName = modelName
        self.providerLabel = providerLabel
        self.totalTokens = totalTokens
        self.estimatedCostUsd = estimatedCostUsd
        self.sessionCount = sessionCount
    }

    public var safeTotalTokens: Int {
        max(0, totalTokens)
    }

    public var safeEstimatedCostUsd: Double? {
        guard let estimatedCostUsd else { return nil }
        return (estimatedCostUsd.isFinite && estimatedCostUsd > 0) ? estimatedCostUsd : 0.0
    }

    public var safeSessionCount: Int {
        max(0, sessionCount)
    }
}

/// Reporting status for an individual machine in a fleet breakdown.
public enum UsageMachineStatus: String, Sendable, Equatable, Hashable {
    case reporting
    case unsupported
    case unreachable
}

/// Per-machine breakdown row rendered strictly at the bottom (`PHIL-07`).
public struct UsageMachineBreakdownItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let totalTokens: Int
    public let estimatedCostUsd: Double
    public let activeSessions: Int
    public let status: UsageMachineStatus

    public init(
        id: String,
        name: String,
        totalTokens: Int,
        estimatedCostUsd: Double,
        activeSessions: Int,
        status: UsageMachineStatus = .reporting
    ) {
        self.id = id
        self.name = name
        self.totalTokens = totalTokens
        self.estimatedCostUsd = estimatedCostUsd
        self.activeSessions = activeSessions
        self.status = status
    }

    public var safeTotalTokens: Int {
        max(0, totalTokens)
    }

    public var safeEstimatedCostUsd: Double {
        (estimatedCostUsd.isFinite && estimatedCostUsd > 0) ? estimatedCostUsd : 0.0
    }

    public var safeActiveSessions: Int {
        max(0, activeSessions)
    }

    /// `PHIL-02` Default Is Silent: reporting machines omit redundant "Healthy" subtitles; exceptions explain themselves.
    public var statusSubtitle: String? {
        switch status {
        case .reporting:
            return nil
        case .unsupported:
            return "Older build doesn't share usage"
        case .unreachable:
            return "Didn't answer — offline or asleep"
        }
    }
}

/// Aggregated top-level overview metrics with NaN-free, non-negative math invariants.
public struct UsageOverviewSummary: Sendable, Equatable, Hashable {
    public let totalTokens: Int
    public let estimatedCostUsd: Double
    public let cachedInputTokens: Int
    public let uncachedInputTokens: Int
    public let outputTokens: Int
    public let activeSessions: Int

    public init(
        totalTokens: Int,
        estimatedCostUsd: Double,
        cachedInputTokens: Int,
        uncachedInputTokens: Int,
        outputTokens: Int,
        activeSessions: Int
    ) {
        self.totalTokens = totalTokens
        self.estimatedCostUsd = estimatedCostUsd
        self.cachedInputTokens = cachedInputTokens
        self.uncachedInputTokens = uncachedInputTokens
        self.outputTokens = outputTokens
        self.activeSessions = activeSessions
    }

    public static let zero = UsageOverviewSummary(
        totalTokens: 0,
        estimatedCostUsd: 0.0,
        cachedInputTokens: 0,
        uncachedInputTokens: 0,
        outputTokens: 0,
        activeSessions: 0
    )

    public var safeTotalTokens: Int {
        max(0, totalTokens)
    }

    public var safeEstimatedCostUsd: Double {
        (estimatedCostUsd.isFinite && estimatedCostUsd > 0) ? estimatedCostUsd : 0.0
    }

    public var safeCachedInputTokens: Int {
        max(0, cachedInputTokens)
    }

    public var safeUncachedInputTokens: Int {
        max(0, uncachedInputTokens)
    }

    public var safeOutputTokens: Int {
        max(0, outputTokens)
    }

    public var safeActiveSessions: Int {
        max(0, activeSessions)
    }

    public var observedInputTokens: Int {
        let (sum, overflow) = safeCachedInputTokens.addingReportingOverflow(safeUncachedInputTokens)
        return overflow ? Int.max : sum
    }

    /// Fraction in `0.0 ... 1.0`, guaranteed finite and overflow-safe even near `Int.max`.
    public var cacheHitRatio: Double {
        let cached = Double(safeCachedInputTokens)
        let observed = cached + Double(safeUncachedInputTokens)
        guard observed.isFinite, observed > 0 else { return 0.0 }
        let ratio = cached / observed
        guard ratio.isFinite else { return 0.0 }
        return min(1.0, max(0.0, ratio))
    }

    public var isEmpty: Bool {
        safeTotalTokens == 0 && safeEstimatedCostUsd == 0.0 && safeActiveSessions == 0
    }
}

/// Complete immutable snapshot for the Usage Tokens & Cost screen.
public struct UsageSnapshot: Sendable, Equatable {
    public let range: UsageRange
    public let overview: UsageOverviewSummary
    public let daily: [UsageDailyPoint]
    public let models: [UsageModelBreakdownItem]
    public let machines: [UsageMachineBreakdownItem]
    public let omittedMachineCount: Int
    public let fleetStatus: UsageFleetLedgerStatus

    public init(
        range: UsageRange,
        overview: UsageOverviewSummary,
        daily: [UsageDailyPoint],
        models: [UsageModelBreakdownItem],
        machines: [UsageMachineBreakdownItem],
        omittedMachineCount: Int = 0,
        fleetStatus: UsageFleetLedgerStatus = .silent
    ) {
        self.range = range
        self.overview = overview
        self.daily = daily
        self.models = models
        self.machines = machines
        self.omittedMachineCount = max(0, omittedMachineCount)
        self.fleetStatus = fleetStatus
    }

    public static func empty(
        range: UsageRange,
        fleetStatus: UsageFleetLedgerStatus = .silent
    ) -> UsageSnapshot {
        UsageSnapshot(
            range: range,
            overview: .zero,
            daily: [],
            models: [],
            machines: [],
            omittedMachineCount: 0,
            fleetStatus: fleetStatus
        )
    }

    public var isLedgerEmpty: Bool {
        overview.isEmpty
            && daily.allSatisfy { $0.safeTotalTokens == 0 && $0.safeEstimatedCostUsd == 0.0 }
            && models.isEmpty
    }

    /// Enforces `PHIL-07` Data Before Lists: `overview` -> `dailyChart` -> `models` -> `byMachine` strictly last.
    public var visibleSections: [UsageSectionKind] {
        var sections: [UsageSectionKind] = [.overview]
        if !daily.isEmpty {
            sections.append(.dailyChart)
        }
        if !models.isEmpty {
            sections.append(.models)
        }
        if !machines.isEmpty || omittedMachineCount > 0 {
            sections.append(.byMachine)
        }
        return sections
    }
}

/// Async load lifecycle for the Usage screen (`UX-STATE-01`).
public enum UsageLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(UsageSnapshot)
    case failed(String)
}

/// Deterministic, locale-independent tabular formatting for Usage tokens, USD cost, ratios, and counts.
public enum UsageFormatting {
    private static let posixLocale = Locale(identifier: "en_US_POSIX")

    public static func formatTokens(_ count: Int) -> String {
        guard count > 0 else { return "0" }
        if count >= 999_950_000 {
            return String(format: "%.2fB", locale: posixLocale, Double(count) / 1_000_000_000.0)
        }
        if count >= 999_950 {
            return String(format: "%.2fM", locale: posixLocale, Double(count) / 1_000_000.0)
        }
        if count >= 1_000 {
            return String(format: "%.1fK", locale: posixLocale, Double(count) / 1_000.0)
        }
        return "\(count)"
    }

    public static func formatUsd(_ amount: Double) -> String {
        guard amount.isFinite, amount > 0 else { return "$0.00" }
        if amount < 0.01 {
            return "<$0.01"
        }
        let formatter = NumberFormatter()
        formatter.locale = posixLocale
        formatter.numberStyle = .decimal
        formatter.minimumFractionDigits = 2
        formatter.maximumFractionDigits = 2
        formatter.usesGroupingSeparator = amount >= 1_000.0
        let formatted = formatter.string(from: NSNumber(value: amount))
            ?? String(format: "%.2f", locale: posixLocale, amount)
        return "$\(formatted)"
    }

    public static func formatPercent(_ ratio: Double) -> String {
        guard ratio.isFinite, ratio > 0 else { return "0%" }
        if ratio >= 1.0 {
            return "100%"
        }
        if ratio < 0.005 {
            return "<1%"
        }
        let rounded = Int((ratio * 100.0).rounded())
        return "\(min(100, max(1, rounded)))%"
    }

    public static func formatCount(_ count: Int) -> String {
        let safe = max(0, count)
        let formatter = NumberFormatter()
        formatter.locale = posixLocale
        formatter.numberStyle = .decimal
        formatter.usesGroupingSeparator = safe >= 1_000
        return formatter.string(from: NSNumber(value: safe)) ?? "\(safe)"
    }
}

/// Service boundary for loading usage snapshots by range.
public protocol UsageServiceProtocol: Sendable {
    func loadUsage(range: UsageRange) async throws -> UsageSnapshot
}

/// Deterministic in-memory preview/demo service for SwiftUI previews and harness verification.
public struct PreviewUsageService: UsageServiceProtocol {
    public init() {}

    public func loadUsage(range: UsageRange) async throws -> UsageSnapshot {
        switch range {
        case .sevenDays:
            return UsageSnapshot(
                range: .sevenDays,
                overview: UsageOverviewSummary(
                    totalTokens: 4_520_000,
                    estimatedCostUsd: 24.80,
                    cachedInputTokens: 2_980_000,
                    uncachedInputTokens: 820_000,
                    outputTokens: 720_000,
                    activeSessions: 28
                ),
                daily: [
                    UsageDailyPoint(id: "2026-12-13", dayKey: "2026-12-13", shortLabel: "Dec 13", totalTokens: 410_000, estimatedCostUsd: 2.20, activeSessions: 3),
                    UsageDailyPoint(id: "2026-12-14", dayKey: "2026-12-14", shortLabel: "Dec 14", totalTokens: 690_000, estimatedCostUsd: 3.70, activeSessions: 5),
                    UsageDailyPoint(id: "2026-12-15", dayKey: "2026-12-15", shortLabel: "Dec 15", totalTokens: 980_000, estimatedCostUsd: 5.45, activeSessions: 6),
                    UsageDailyPoint(id: "2026-12-16", dayKey: "2026-12-16", shortLabel: "Dec 16", totalTokens: 520_000, estimatedCostUsd: 2.85, activeSessions: 4),
                    UsageDailyPoint(id: "2026-12-17", dayKey: "2026-12-17", shortLabel: "Dec 17", totalTokens: 810_000, estimatedCostUsd: 4.30, activeSessions: 4),
                    UsageDailyPoint(id: "2026-12-18", dayKey: "2026-12-18", shortLabel: "Dec 18", totalTokens: 640_000, estimatedCostUsd: 3.60, activeSessions: 3),
                    UsageDailyPoint(id: "2026-12-19", dayKey: "2026-12-19", shortLabel: "Dec 19", totalTokens: 470_000, estimatedCostUsd: 2.70, activeSessions: 3),
                ],
                models: [
                    UsageModelBreakdownItem(id: "claude-opus-4-6", modelName: "Claude Opus 4.6", providerLabel: "Anthropic", totalTokens: 2_180_000, estimatedCostUsd: 13.40, sessionCount: 12),
                    UsageModelBreakdownItem(id: "gpt-6-3-astra", modelName: "GPT-6.3 Astra", providerLabel: "OpenAI", totalTokens: 1_490_000, estimatedCostUsd: 8.10, sessionCount: 10),
                    UsageModelBreakdownItem(id: "gemini-4-neon", modelName: "Gemini 4 Neon", providerLabel: "Google", totalTokens: 850_000, estimatedCostUsd: 3.30, sessionCount: 6),
                ],
                machines: [
                    UsageMachineBreakdownItem(id: "mac-studio", name: "Mac Studio", totalTokens: 2_820_000, estimatedCostUsd: 15.60, activeSessions: 17, status: .reporting),
                    UsageMachineBreakdownItem(id: "macbook-pro", name: "MacBook Pro", totalTokens: 1_700_000, estimatedCostUsd: 9.20, activeSessions: 11, status: .reporting),
                    UsageMachineBreakdownItem(id: "mac-mini", name: "Mac mini", totalTokens: 0, estimatedCostUsd: 0, activeSessions: 0, status: .unreachable),
                ],
                omittedMachineCount: 0,
                fleetStatus: .silent
            )
        case .thirtyDays:
            return UsageSnapshot(
                range: .thirtyDays,
                overview: UsageOverviewSummary(
                    totalTokens: 18_400_000,
                    estimatedCostUsd: 98.40,
                    cachedInputTokens: 12_600_000,
                    uncachedInputTokens: 3_100_000,
                    outputTokens: 2_700_000,
                    activeSessions: 112
                ),
                daily: [
                    UsageDailyPoint(id: "2026-11-25", dayKey: "2026-11-25", shortLabel: "Nov 25", totalTokens: 2_800_000, estimatedCostUsd: 14.90, activeSessions: 18),
                    UsageDailyPoint(id: "2026-12-01", dayKey: "2026-12-01", shortLabel: "Dec 1", totalTokens: 3_600_000, estimatedCostUsd: 19.20, activeSessions: 22),
                    UsageDailyPoint(id: "2026-12-07", dayKey: "2026-12-07", shortLabel: "Dec 7", totalTokens: 4_100_000, estimatedCostUsd: 21.80, activeSessions: 25),
                    UsageDailyPoint(id: "2026-12-13", dayKey: "2026-12-13", shortLabel: "Dec 13", totalTokens: 3_380_000, estimatedCostUsd: 17.70, activeSessions: 19),
                    UsageDailyPoint(id: "2026-12-19", dayKey: "2026-12-19", shortLabel: "Dec 19", totalTokens: 4_520_000, estimatedCostUsd: 24.80, activeSessions: 28),
                ],
                models: [
                    UsageModelBreakdownItem(id: "claude-opus-4-6", modelName: "Claude Opus 4.6", providerLabel: "Anthropic", totalTokens: 9_100_000, estimatedCostUsd: 54.20, sessionCount: 52),
                    UsageModelBreakdownItem(id: "gpt-6-3-astra", modelName: "GPT-6.3 Astra", providerLabel: "OpenAI", totalTokens: 6_200_000, estimatedCostUsd: 31.80, sessionCount: 39),
                    UsageModelBreakdownItem(id: "gemini-4-neon", modelName: "Gemini 4 Neon", providerLabel: "Google", totalTokens: 3_100_000, estimatedCostUsd: 12.40, sessionCount: 21),
                ],
                machines: [
                    UsageMachineBreakdownItem(id: "mac-studio", name: "Mac Studio", totalTokens: 11_400_000, estimatedCostUsd: 61.10, activeSessions: 68, status: .reporting),
                    UsageMachineBreakdownItem(id: "macbook-pro", name: "MacBook Pro", totalTokens: 7_000_000, estimatedCostUsd: 37.30, activeSessions: 44, status: .reporting),
                ],
                omittedMachineCount: 0,
                fleetStatus: .silent
            )
        case .all:
            return UsageSnapshot(
                range: .all,
                overview: UsageOverviewSummary(
                    totalTokens: 64_900_000,
                    estimatedCostUsd: 342.15,
                    cachedInputTokens: 46_200_000,
                    uncachedInputTokens: 10_400_000,
                    outputTokens: 8_300_000,
                    activeSessions: 384
                ),
                daily: [
                    UsageDailyPoint(id: "2026-09", dayKey: "2026-09-01", shortLabel: "Sep", totalTokens: 11_200_000, estimatedCostUsd: 59.40, activeSessions: 74),
                    UsageDailyPoint(id: "2026-10", dayKey: "2026-10-01", shortLabel: "Oct", totalTokens: 15_800_000, estimatedCostUsd: 84.10, activeSessions: 95),
                    UsageDailyPoint(id: "2026-11", dayKey: "2026-11-01", shortLabel: "Nov", totalTokens: 19_500_000, estimatedCostUsd: 100.25, activeSessions: 103),
                    UsageDailyPoint(id: "2026-12", dayKey: "2026-12-01", shortLabel: "Dec", totalTokens: 18_400_000, estimatedCostUsd: 98.40, activeSessions: 112),
                ],
                models: [
                    UsageModelBreakdownItem(id: "claude-opus-4-6", modelName: "Claude Opus 4.6", providerLabel: "Anthropic", totalTokens: 32_500_000, estimatedCostUsd: 189.60, sessionCount: 182),
                    UsageModelBreakdownItem(id: "gpt-6-3-astra", modelName: "GPT-6.3 Astra", providerLabel: "OpenAI", totalTokens: 21_900_000, estimatedCostUsd: 112.40, sessionCount: 134),
                    UsageModelBreakdownItem(id: "gemini-4-neon", modelName: "Gemini 4 Neon", providerLabel: "Google", totalTokens: 10_500_000, estimatedCostUsd: 40.15, sessionCount: 68),
                ],
                machines: [
                    UsageMachineBreakdownItem(id: "mac-studio", name: "Mac Studio", totalTokens: 41_200_000, estimatedCostUsd: 218.50, activeSessions: 244, status: .reporting),
                    UsageMachineBreakdownItem(id: "macbook-pro", name: "MacBook Pro", totalTokens: 23_700_000, estimatedCostUsd: 123.65, activeSessions: 140, status: .reporting),
                ],
                omittedMachineCount: 0,
                fleetStatus: .silent
            )
        }
    }
}
