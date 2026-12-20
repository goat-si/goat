import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The usage screen's data seam.
public protocol UsageServiceProtocol: Sendable {
    /// Usage for the selected range window (RN useUsage(window), UsageRouteScreen.tsx:133-136).
    func loadUsage(window: UsageWindow) async throws -> UsageSnapshot
    /// Usage for the selected range window with explicit cache-reuse vs forced refresh control.
    func loadUsage(window: UsageWindow, forceRefresh: Bool) async throws -> UsageSnapshot
    func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome
}

public extension UsageServiceProtocol {
    func loadUsage(window: UsageWindow, forceRefresh: Bool) async throws -> UsageSnapshot {
        try await loadUsage(window: window)
    }
}

/// Live client-backed Usage service adapting the paired workspace snapshot so Usage always reflects
/// paired environments, top-right filter menu, and RN empty/populated limit states.
public final class ClientUsageService: UsageServiceProtocol, @unchecked Sendable {
    private static let snapshotCacheTTLSeconds: TimeInterval = 60.0
    private static let maxConcurrentHostQueries = 4

    private let client: any GoatCoreClientProtocol
    private let cacheLock = NSLock()
    private var cachedWorkspace: (fetchedAt: Date, snapshot: WorkspaceSnapshot)?

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func loadUsage(window: UsageWindow) async throws -> UsageSnapshot {
        try await loadUsage(window: window, forceRefresh: true)
    }

    public func loadUsage(window: UsageWindow, forceRefresh: Bool) async throws -> UsageSnapshot {
        let now = Date()
        let snapshot: WorkspaceSnapshot
        if !forceRefresh,
           let cached = cacheLock.withLock({ cachedWorkspace }),
           now.timeIntervalSince(cached.fetchedAt) < Self.snapshotCacheTTLSeconds {
            snapshot = cached.snapshot
        } else {
            let fresh = try await client.loadWorkspaceSnapshot()
            cacheLock.withLock {
                cachedWorkspace = (fetchedAt: Date(), snapshot: fresh)
            }
            snapshot = fresh
        }

        let liveClient = try? await mobileLiveClient(client)
        let machines = snapshot.machines
        var orderedRecords = Array<UsageEnvironmentRecord?>(repeating: nil, count: machines.count)

        try await withThrowingTaskGroup(of: (Int, UsageEnvironmentRecord).self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < machines.count else { return }
                let idx = nextIdx
                let machine = machines[idx]
                nextIdx += 1
                group.addTask {
                    let online = machine.status == .online || machine.status == .degraded
                    if online, let liveClient {
                        do {
                            let liveRecord = try await liveClient.queryUsageLedgerRecord(
                                environmentID: machine.id,
                                label: machine.name,
                                window: window,
                                forceRefresh: forceRefresh
                            )
                            return (idx, liveRecord)
                        } catch is CancellationError {
                            throw CancellationError()
                        } catch {
                            let msg = error.localizedDescription
                            let lower = msg.lowercased()
                            let missingScope: Bool = {
                                #if canImport(GoatClientCore)
                                if let kind = ArtifactsClientError.classifyWireRPCErrorKind(rawMessage: msg),
                                   kind == "forbidden" || kind == "unauthorized" {
                                    return true
                                }
                                #endif
                                return lower.contains("diagnostics") || lower.contains("permission")
                                    || lower.contains("scope") || lower.contains("denied") || lower.contains("forbidden")
                            }()
                            return (idx, UsageEnvironmentRecord(
                                id: machine.id,
                                label: machine.name,
                                enabled: true,
                                connected: true,
                                hubEnabled: false,
                                canReadDiagnostics: !missingScope,
                                error: msg,
                                hasSummary: false,
                                totals: .zero,
                                limits: []
                            ))
                        }
                    } else {
                        return (idx, UsageEnvironmentRecord(
                            id: machine.id,
                            label: machine.name,
                            enabled: true,
                            connected: online,
                            hubEnabled: false,
                            hasSummary: false,
                            totals: .zero,
                            limits: []
                        ))
                    }
                }
            }
            for _ in 0..<min(Self.maxConcurrentHostQueries, machines.count) { enqueue() }
            for try await (idx, record) in group {
                orderedRecords[idx] = record
                enqueue()
            }
        }

        let environments = orderedRecords.compactMap { $0 }
        let fleetMachines: [UsageFleetMachine] = machines.map { machine in
            let online = machine.status == .online || machine.status == .degraded
            return UsageFleetMachine(
                id: machine.id,
                name: machine.name,
                online: online,
                runningCount: machine.activeThreadCount,
                statusLabel: online ? "Connected" : "Offline"
            )
        }
        return UsageSnapshot(
            environments: environments,
            fleetMachines: fleetMachines
        )
    }

    public func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome {
        _ = accountID
        throw GoatCoreError.rpcFailure(
            message: "Reset credits can only be redeemed from GOAT on desktop."
        )
    }
}

#if DEBUG
/// Sample rows for SwiftUI previews and headless evidence only. Production never constructs this.
public struct PreviewUsageService: UsageServiceProtocol {
    public init() {}

    public func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome {
        _ = accountID
        return .reset
    }

    public func loadUsage(window: UsageWindow) async throws -> UsageSnapshot {
        let days = ["2026-12-13", "2026-12-14", "2026-12-15", "2026-12-16", "2026-12-17", "2026-12-18", "2026-12-19"]
        let allDays = days.enumerated().map { index, day in
            Self.bucket(key: day, tokens: 200_000 + index * 40_000, cost: 1.1 + Double(index) * 0.2, sessions: 2 + index)
        }
        // A window answers with its own days only, as a host would (sinceDay...untilDay).
        let daily = allDays.filter { $0.key >= window.sinceDay && $0.key <= window.untilDay }
        let tokens = daily.reduce(0) { $0 + $1.totalTokens }
        let cost = daily.reduce(0.0) { $0 + $1.costUsd }
        let sessions = daily.reduce(0) { $0 + $1.sessions }
        let today = daily.last
        let hourly: [UsageBucket] = today.map { day in
            [("09", 2, 5), ("11", 1, 4), ("14", 7, 20)].map { hour, numerator, denominator in
                Self.bucket(key: "\(day.key)T\(hour):00:00.000Z", tokens: day.totalTokens * numerator / denominator,
                            cost: day.costUsd * Double(numerator) / Double(denominator), sessions: 1)
            }
        } ?? []
        let environment = UsageEnvironmentRecord(
            id: "studio",
            label: "Mac Studio",
            enabled: true,
            connected: true,
            hubEnabled: true,
            daily: daily,
            hourly: hourly,
            totals: UsageTotals(
                totalTokens: tokens,
                costUsd: cost,
                sessions: sessions,
                cachedInputTokens: tokens * 45 / 100,
                uncachedInputTokens: tokens / 5,
                cacheCreationTokens: tokens / 100,
                outputTokens: tokens * 15 / 100,
                reasoningTokens: tokens / 50,
                cacheSavingsUsd: cost * 0.3,
                unpricedShare: 0.04,
                categoryCost: UsageCategoryCost(input: cost * 0.28, cacheRead: cost * 0.1, cacheWrite: cost * 0.05, output: cost * 0.57),
                speedCost: UsageSpeedCost(standard: cost * 0.76, fast: cost * 0.2, premium: cost * 0.04)
            ),
            providers: Self.split(tokens: tokens, cost: cost),
            models: [
                UsageModelRow(id: "codex:gpt", provider: .codex, model: "gpt-6.1", totalTokens: tokens * 3 / 5, costUsd: cost * 0.6),
            ],
            limits: [
                UsageLimitAccount(
                    id: "codex-1",
                    provider: .codex,
                    name: "Codex",
                    plan: "Pro",
                    status: .ready,
                    windows: [UsageLimitWindow(id: "week", label: "Weekly", usedPercent: 37)],
                    resetCredits: UsageResetCredits(availableCount: 2, expiresIn: "3d 0h", canManage: true),
                    signedInLabels: ["Mac Studio"]
                ),
            ]
        )
        return UsageSnapshot(
            environments: [environment, UsageEnvironmentRecord(
                id: "laptop", label: "Laptop", enabled: true, connected: true,
                totals: UsageTotals(categoryCost: .init(), speedCost: .init()),
                limits: [.init(id: "codex-1", provider: .codex, name: "Codex",
                    windows: [.init(id: "day", label: "Daily", usedPercent: 20, kind: "rolling")],
                    signedInLabels: ["Laptop"])]
            )],
            peers: [.init(id: "peer", name: "Mac mini", viaEnvironmentID: "studio", online: true)],
            fleetMachines: [
                UsageFleetMachine(id: "studio", name: "Mac Studio", online: true, runningCount: 1, statusLabel: "Connected"),
                UsageFleetMachine(id: "laptop", name: "Laptop", online: true, statusLabel: "Connected"),
            ],
            peerLedgers: ["peer": environment],
            peerLimits: ["peer": environment.limits]
        )
    }

    /// Codex 60 percent, Claude Code 40 percent, so every column adds up to its own total.
    private static func split(tokens: Int, cost: Double) -> [UsageProviderAmount] {
        [
            UsageProviderAmount(provider: .codex, totalTokens: tokens * 3 / 5, costUsd: cost * 0.6),
            UsageProviderAmount(provider: .claude, totalTokens: tokens * 2 / 5, costUsd: cost * 0.4),
        ]
    }

    private static func bucket(key: String, tokens: Int, cost: Double, sessions: Int) -> UsageBucket {
        UsageBucket(key: key, totalTokens: tokens, costUsd: cost, sessions: sessions, byProvider: split(tokens: tokens, cost: cost))
    }
}
#endif
