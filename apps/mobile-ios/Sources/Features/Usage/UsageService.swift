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
    /// On-demand scoped ledger query for a single remote fleet peer (`query_usage { machine }`).
    func loadPeerUsage(peer: UsagePeer, window: UsageWindow, forceRefresh: Bool) async -> UsagePeerLedgerQueryResult
    /// Asks these computers to check their providers' limits again. Returns the ids of the ones that could not.
    func refreshLimits(on targets: [UsageLimitsRefreshTarget]) async throws -> Set<String>
    func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome
    func consumeResetCredit(accountID: String, environmentID: String?, creditID: String?) async throws -> UsageResetCreditResult
}

public extension UsageServiceProtocol {
    func loadUsage(window: UsageWindow, forceRefresh: Bool) async throws -> UsageSnapshot {
        try await loadUsage(window: window)
    }

    func loadPeerUsage(peer: UsagePeer, window: UsageWindow, forceRefresh: Bool) async -> UsagePeerLedgerQueryResult {
        _ = (peer, window, forceRefresh)
        return .failed
    }

    func consumeResetCredit(accountID: String, environmentID: String?, creditID: String?) async throws -> UsageResetCreditResult {
        _ = (environmentID, creditID)
        let outcome = try await consumeResetCredit(accountID: accountID)
        return UsageResetCreditResult(outcome: outcome, warning: nil)
    }
}

/// Live client-backed Usage service adapting the paired workspace snapshot so Usage always reflects
/// paired environments, top-right filter menu, and RN empty/populated limit states.
public final class ClientUsageService: UsageServiceProtocol, @unchecked Sendable {
    private static let snapshotCacheTTLSeconds: TimeInterval = 60.0
    private static let maxConcurrentHostQueries = 4

    let client: any GoatCoreClientProtocol
    private let widgetPublisher: (any UsageWidgetPublishing)?
    private let cacheLock = NSLock()
    private var cachedWorkspace: (fetchedAt: Date, snapshot: WorkspaceSnapshot)?

    public init(
        client: any GoatCoreClientProtocol,
        widgetPublisher: (any UsageWidgetPublishing)? = AppGroupUsageWidgetPublisher.live
    ) {
        self.client = client
        self.widgetPublisher = widgetPublisher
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
        let pairedEnvIDs: Set<String> = liveClient?.pairedEnvironmentIDsSnapshot() ?? Set(machines.map(\.id))
        let directMachines = liveClient != nil
            ? machines.filter { pairedEnvIDs.contains($0.id) }
            : machines
        var orderedRecords = Array<UsageEnvironmentRecord?>(repeating: nil, count: directMachines.count)

        try await withThrowingTaskGroup(of: (Int, UsageEnvironmentRecord).self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < directMachines.count else { return }
                let idx = nextIdx
                let machine = directMachines[idx]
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
                            let raw = error.englishDescription, lower = raw.lowercased()
                            let missingScope: Bool = {
                                #if canImport(GoatClientCore)
                                if let kind = ArtifactsClientError.classifyWireRPCErrorKind(rawMessage: raw),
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
            for _ in 0..<min(Self.maxConcurrentHostQueries, directMachines.count) { enqueue() }
            for try await (idx, record) in group {
                orderedRecords[idx] = record
                enqueue()
            }
        }

        let environments = orderedRecords.compactMap { $0 }
        widgetPublisher?.publish(environments: environments, now: Date())
        let peers = liveClient?.liveUsageFleetPeers(excludingMachineIDs: pairedEnvIDs) ?? []

        // Count live person-routed inbox items per canonical machine for Fleet overview `needsAttention`.
        let liveInbox = inboxLiveItems(snapshot.inboxItems, machines: machines)
        var attentionByMachine: [String: Int] = [:]
        for item in liveInbox where !item.routedToParent {
            attentionByMachine[item.machineID, default: 0] += 1
        }

        // P1-7: Query real scoped fleet ledger across ALL connected hubs hosting remote peers
        // (`query_usage { fleet: true }`); when only directly paired environments exist (>1),
        // aggregate in-memory without extra RPCs.
        var fleetLedgerStatus: UsageFleetLedgerStatus?
        var fleetLedgerHost: String?
        var fleetLedgerMachines: [UsageMachineLedgerRow] = []
        var fleetOmittedMachines = 0
        var fleetTotals: UsageTotals?
        var fleetProviders: [UsageProviderAmount] = []
        var fleetDaily: [UsageBucket] = []
        var fleetHourly: [UsageBucket] = []
        var peerLedgers: [String: UsageEnvironmentRecord] = [:]

        if !peers.isEmpty, let liveClient {
            let connectedEnvIDs = Set(environments.filter(\.connected).map(\.id))
            var hubIDs: [String] = []
            var seenHubIDs = Set<String>()
            for peer in peers where !peer.viaEnvironmentID.isEmpty && connectedEnvIDs.contains(peer.viaEnvironmentID) {
                if seenHubIDs.insert(peer.viaEnvironmentID).inserted {
                    hubIDs.append(peer.viaEnvironmentID)
                }
            }
            if hubIDs.isEmpty, let fallbackHub = environments.first(where: { $0.connected })?.id {
                hubIDs.append(fallbackHub)
            }
            if !hubIDs.isEmpty {
                let firstLabel = environments.first(where: { $0.id == hubIDs[0] })?.label ?? hubIDs[0]
                fleetLedgerHost = firstLabel
                var readyByHub: [(hubID: String, record: UsageEnvironmentRecord, scopeMachines: [UsageMachineLedgerRow], omittedMachines: Int)] = []
                var sawUnsupported = false
                var sawFailed = false

                await withTaskGroup(of: (String, UsageFleetLedgerQueryResult).self) { group in
                    for hubID in hubIDs.prefix(Self.maxConcurrentHostQueries) {
                        let label = environments.first(where: { $0.id == hubID })?.label ?? hubID
                        group.addTask {
                            let res = await liveClient.queryFleetUsageLedger(
                                environmentID: hubID,
                                hostLabel: label,
                                window: window,
                                forceRefresh: forceRefresh
                            )
                            return (hubID, res)
                        }
                    }
                    for await (hubID, result) in group {
                        switch result {
                        case .ready(let record, let scopeMachines, let omittedMachines):
                            // P1-3: Normalize paired hub/host `nodeId` rows to their paired `environmentID`
                            // so tapping a paired Hub in "By machine" routes cleanly to that environment.
                            let normalizedRows = scopeMachines.map { row in
                                let canonicalID = liveClient.canonicalPairedEnvironmentID(forNodeID: row.id) ?? row.id
                                return UsageMachineLedgerRow(
                                    id: canonicalID,
                                    name: row.name,
                                    status: row.status,
                                    totals: row.totals
                                )
                            }
                            readyByHub.append((hubID: hubID, record: record, scopeMachines: normalizedRows, omittedMachines: omittedMachines))
                        case .unsupported:
                            sawUnsupported = true
                        case .failed:
                            sawFailed = true
                        }
                    }
                }

                // P1-2: Sort deterministically (most `.reporting` machines first, then `hubID`) and only
                // merge disjoint reporting meshes into `fleetTotals` so overlapping hubs never double-count.
                readyByHub.sort { lhs, rhs in
                    let lhsCount = lhs.scopeMachines.filter { $0.status == .reporting }.count
                    let rhsCount = rhs.scopeMachines.filter { $0.status == .reporting }.count
                    if lhsCount != rhsCount { return lhsCount > rhsCount }
                    return lhs.hubID < rhs.hubID
                }

                var disjointRecords: [UsageEnvironmentRecord] = []
                var mergedReportingIDs = Set<String>()
                var mergedMachinesByID: [String: UsageMachineLedgerRow] = [:]
                var machineOrder: [String] = []

                for entry in readyByHub {
                    let reportingIDs = Set(entry.scopeMachines.filter { $0.status == .reporting }.map(\.id))
                    if disjointRecords.isEmpty || (!reportingIDs.isEmpty && reportingIDs.isDisjoint(with: mergedReportingIDs)) {
                        disjointRecords.append(entry.record)
                        mergedReportingIDs.formUnion(reportingIDs)
                        fleetOmittedMachines += max(0, entry.omittedMachines)
                    } else {
                        fleetOmittedMachines = max(fleetOmittedMachines, entry.omittedMachines)
                    }
                    for row in entry.scopeMachines {
                        if let existing = mergedMachinesByID[row.id] {
                            if Self.fleetRowRank(row.status) > Self.fleetRowRank(existing.status)
                                || (row.status == existing.status && row.totals != nil && existing.totals == nil) {
                                mergedMachinesByID[row.id] = row
                            }
                        } else {
                            machineOrder.append(row.id)
                            mergedMachinesByID[row.id] = row
                        }
                    }
                }

                if !disjointRecords.isEmpty {
                    fleetLedgerStatus = .ready
                    fleetLedgerMachines = machineOrder.compactMap { mergedMachinesByID[$0] }
                    if disjointRecords.count == 1, let single = disjointRecords.first {
                        fleetTotals = single.totals
                        fleetProviders = single.providers
                        fleetDaily = single.daily
                        fleetHourly = single.hourly
                    } else {
                        let merged = mergeUsage(disjointRecords)
                        fleetTotals = merged.totals
                        fleetProviders = merged.providers
                        fleetDaily = merged.daily
                        fleetHourly = merged.hourly
                    }
                } else if sawUnsupported && !sawFailed {
                    fleetLedgerStatus = .unsupported
                } else {
                    fleetLedgerStatus = .failed
                }
            }
        } else if environments.count > 1 {
            let merged = mergeUsage(environments)
            fleetLedgerStatus = .ready
            fleetTotals = merged.totals
            fleetProviders = merged.providers
            fleetDaily = merged.daily
            fleetHourly = merged.hourly
            fleetLedgerMachines = environments.map { env in
                UsageMachineLedgerRow(
                    id: env.id,
                    name: env.label,
                    status: env.connected ? .reporting : .offline,
                    totals: env.connected && env.hasSummary ? env.totals : nil
                )
            }
        }

        // Build peer summaries from reporting scope entries when full per-peer ledgers haven't been queried yet.
        let scopeByID = Dictionary(fleetLedgerMachines.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        for peer in peers {
            if let row = scopeByID[peer.id], row.status == .reporting, let totals = row.totals {
                peerLedgers[peer.id] = UsageEnvironmentRecord(
                    id: peer.id,
                    label: peer.name,
                    enabled: true,
                    connected: peer.online,
                    hasSummary: totals.totalTokens > 0 || totals.costUsd > 0,
                    totals: totals
                )
            }
        }

        let connectedLabel = GoatL10n.string(.libraryConnected)
        let offlineLabel = GoatL10n.string(.commonOffline)
        var fleetMachines: [UsageFleetMachine] = machines.map { machine in
            let online = machine.status == .online || machine.status == .degraded
            return UsageFleetMachine(
                id: machine.id,
                name: machine.name,
                online: online,
                runningCount: machine.activeThreadCount,
                needsAttention: attentionByMachine[machine.id] ?? 0,
                statusLabel: online ? connectedLabel : offlineLabel
            )
        }
        var seenFleetIDs = Set(fleetMachines.map(\.id))
        for peer in peers where seenFleetIDs.insert(peer.id).inserted {
            fleetMachines.append(UsageFleetMachine(
                id: peer.id,
                name: peer.name,
                online: peer.online,
                runningCount: 0,
                needsAttention: attentionByMachine[peer.id] ?? 0,
                statusLabel: peer.online ? connectedLabel : offlineLabel
            ))
        }

        return UsageSnapshot(
            environments: environments,
            peers: peers,
            fleetMachines: fleetMachines,
            fleetLedgerStatus: fleetLedgerStatus,
            fleetLedgerHost: fleetLedgerHost,
            fleetLedgerMachines: fleetLedgerMachines,
            fleetOmittedMachines: fleetOmittedMachines,
            fleetTotals: fleetTotals,
            fleetProviders: fleetProviders,
            fleetDaily: fleetDaily,
            fleetHourly: fleetHourly,
            peerLedgers: peerLedgers
        )
    }

    private static func fleetRowRank(_ status: UsageMachineLedgerStatus) -> Int {
        switch status {
        case .reporting: return 2
        case .unsupported: return 1
        case .offline: return 0
        }
    }

    public func loadPeerUsage(
        peer: UsagePeer,
        window: UsageWindow,
        forceRefresh: Bool
    ) async -> UsagePeerLedgerQueryResult {
        guard let liveClient = try? await mobileLiveClient(client) else { return .failed }
        return await liveClient.queryPeerUsageLedger(
            viaEnvironmentID: peer.viaEnvironmentID,
            peer: peer,
            window: window,
            forceRefresh: forceRefresh
        )
    }

    public func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome {
        try await consumeResetCredit(accountID: accountID, environmentID: nil, creditID: nil).outcome
    }

    public func consumeResetCredit(
        accountID: String,
        environmentID: String?,
        creditID: String?
    ) async throws -> UsageResetCreditResult {
        let liveClient = try await mobileLiveClient(client)
        let resolvedEnvID: String? = {
            if let explicit = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
                return explicit
            }
            return cacheLock.withLock {
                cachedWorkspace?.snapshot.machines.first(where: { $0.status == .online || $0.status == .degraded })?.id
            }
        }()
        let result = try await liveClient.consumeUsageResetCredit(
            environmentID: resolvedEnvID,
            accountID: accountID,
            creditID: creditID
        )
        if result.outcome == .reset {
            cacheLock.withLock { cachedWorkspace = nil }
        }
        return result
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
