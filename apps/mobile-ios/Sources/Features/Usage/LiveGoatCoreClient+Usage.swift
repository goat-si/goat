import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public struct UsageResetCountdownProjection: Sendable, Equatable {
    public let delayMs: Int64
    public let isExpired: Bool
    public let durationLabel: String
    public let quotaResetSuffix: String
    public let evenPaceRemainingPct: Int?
}

/// What the hubs together know about the usage of all computers.
struct UsageFleetLedger: Sendable, Equatable {
    var status: UsageFleetLedgerStatus?
    var machines: [UsageMachineLedgerRow] = []
    var omittedMachines = 0
    var totals: UsageTotals?
    var providers: [UsageProviderAmount] = []
    var daily: [UsageBucket] = []
    var hourly: [UsageBucket] = []
}

/// The usage functions of the shared core. Without it they answer nothing, and the screens show no usage.
public enum UsageRustBridge {
    public static func normalizeProviderKind(_ raw: String?) -> UsageProviderKind? {
        guard let raw else { return nil }
        #if canImport(GoatClientCore)
        return GoatClientCore.usageNormalizeProviderKind(raw: raw).flatMap(UsageProviderKind.init(rawValue:))
        #else
        return UsageProviderKind(rawValue: raw)
        #endif
    }

    public static func sanitizeWidgetDeepLink(_ url: String) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.usageSanitizeWidgetDeepLink(url: url)
        #else
        return ""
        #endif
    }

    public static func resetCountdown(
        resetsAtRfc3339: String? = nil,
        resetsAtEpochMs: Int64? = nil,
        nowEpochMs: Int64,
        observedAtEpochMs: Int64? = nil,
        windowDurationMins: Int32? = nil
    ) -> UsageResetCountdownProjection? {
        #if canImport(GoatClientCore)
        guard let cd = try? GoatClientCore.usageCalculateResetCountdown(
            resetsAtRfc3339: resetsAtRfc3339,
            resetsAtEpochMs: resetsAtEpochMs,
            nowEpochMs: nowEpochMs,
            observedAtEpochMs: observedAtEpochMs,
            windowDurationMins: windowDurationMins
        ) else { return nil }
        return UsageResetCountdownProjection(
            delayMs: cd.delayMs,
            isExpired: cd.isExpired,
            durationLabel: cd.durationLabel,
            quotaResetSuffix: cd.quotaResetSuffix,
            evenPaceRemainingPct: cd.evenPaceRemainingPct.map(Int.init)
        )
        #else
        return nil
        #endif
    }

    static func days(of range: UsageRange, today: String) -> (since: String, until: String)? {
        #if canImport(GoatClientCore)
        return (try? GoatClientCore.usageRangeDays(range: range.rawValue, today: today)).map { ($0.sinceDay, $0.untilDay) }
        #else
        return nil
        #endif
    }

    static func series(of sources: [UsageEnvironmentRecord], range: UsageRange, metric: UsageChartMetric, today: String) -> UsageSeries? {
        #if canImport(GoatClientCore)
        guard let computers = computersJSON(sources), let json = try? GoatClientCore.usageProjectSeriesJson(
            environmentsJson: computers, range: range.rawValue, metric: metric.rawValue, today: today
        ) else { return nil }
        return decode(UsageSeries.self, json)
        #else
        return nil
        #endif
    }

    /// Adds up computers that are connected to this app. Their rows are known without asking a hub.
    static func merge(_ sources: [UsageEnvironmentRecord]) -> UsageFleetLedger? {
        #if canImport(GoatClientCore)
        guard let computers = computersJSON(sources), let envelope = try? GoatClientCore.usageAggregateFleetJson(
            environmentsJson: computers, fleetOverviewJson: nil, nowEpochMs: epochMs()
        ), let sum = decode(Envelope<Merged>.self, envelope.payloadJson)?.data else { return nil }
        return UsageFleetLedger(status: .ready, totals: sum.totals, providers: sum.providers, daily: sum.daily, hourly: sum.hourly)
        #else
        return nil
        #endif
    }

    #if canImport(GoatClientCore)
    /// Adds up the answers of several hubs. A computer that two hubs know counts once.
    static func fleet(
        hubs: [(id: String, label: String, rawJSON: String)], environmentByNode: [String: String], window: UsageWindow
    ) -> UsageFleetLedger? {
        guard let result = try? GoatClientCore.usageAggregateFleetWithCollapse(input: FfiFleetUsageCollapseInput(
            hubPayloads: hubs.map { FfiFleetHubUsageInput(hubEnvironmentId: $0.id, hubLabel: $0.label, rawJson: $0.rawJSON) },
            pairedNodeMappings: environmentByNode.map { FfiPairedNodeMapping(nodeId: $0.key, environmentId: $0.value) },
            peers: [], collapseScope: .allEnvironments,
            sinceDay: window.sinceDay, untilDay: window.untilDay, nowEpochMs: epochMs(), localeTag: nil
        )), result.fleetLedgerStatus == .ready else { return nil }
        return UsageFleetLedger(
            status: .ready,
            machines: result.machines.map {
                UsageMachineLedgerRow(id: $0.id, name: $0.name, status: UsageMachineLedgerStatus($0.status), totals: $0.totals.map(UsageTotals.init))
            },
            omittedMachines: Int(clamping: result.omittedMachines),
            totals: result.totals.map(UsageTotals.init),
            providers: decode([UsageProviderAmount].self, result.providersJson) ?? [],
            daily: decode([UsageBucket].self, result.dailyJson) ?? [],
            hourly: decode([UsageBucket].self, result.hourlyJson) ?? []
        )
    }

    static func ledger(environmentID: String, label: String, rawJSON: String, window: UsageWindow) -> Ledger? {
        guard let envelope = try? GoatClientCore.usageProjectLedgerJson(
            environmentId: environmentID, label: label, rawLedgerJson: rawJSON,
            sinceDay: window.sinceDay, untilDay: window.untilDay, nowEpochMs: epochMs(), fallbackLimitsJson: nil
        ) else { return nil }
        return decode(Envelope<Ledger>.self, envelope.payloadJson)?.data
    }

    static func epochMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    private static func decode<T: Decodable>(_ type: T.Type, _ json: String) -> T? {
        try? JSONDecoder().decode(type, from: Data(json.utf8))
    }

    private static func computersJSON(_ sources: [UsageEnvironmentRecord]) -> String? {
        let computers = sources.map {
            Computer(environmentId: $0.id, label: $0.label, totals: $0.totals, providers: $0.providers,
                     models: $0.models, daily: $0.daily, hourly: $0.hourly)
        }
        return (try? JSONEncoder().encode(computers)).map { String(decoding: $0, as: UTF8.self) }
    }

    private struct Computer: Encodable {
        let environmentId: String, label: String, totals: UsageTotals
        let providers: [UsageProviderAmount], models: [UsageModelRow], daily: [UsageBucket], hourly: [UsageBucket]
    }

    private struct Envelope<T: Decodable>: Decodable { let data: T }

    private struct Merged: Decodable {
        let totals: UsageTotals, providers: [UsageProviderAmount], daily: [UsageBucket], hourly: [UsageBucket]
    }

    struct Ledger: Decodable {
        let hasSummary: Bool, totals: UsageTotals
        let providers: [UsageProviderAmount], models: [UsageModelRow], daily: [UsageBucket], hourly: [UsageBucket]
        private let limits: [RustUsageLimitAccount]

        func limitAccounts(machineLabel: String) -> [UsageLimitAccount] { limits.compactMap { $0.toModel(machineLabel: machineLabel) } }
    }

    private struct RustUsageLimitAccount: Decodable {
        let id: String; let provider: String; let name: String; let email: String?; let plan: String?
        let status: String; let releaseAtEpochMs: Int64?; let note: String?
        let windows: [RustUsageLimitWindow]; let resetCredits: RustUsageResetCredits?
        let signedInLabels: [String]; let sourceLabel: String?; let zeroSpendCap: Bool?; let checkedAtEpochMs: Int64?
        func toModel(machineLabel: String) -> UsageLimitAccount? {
            guard let p = UsageProviderKind(rawValue: provider) else { return nil }
            let st = UsageLimitStatus(rawValue: status) ?? .unknown
            return UsageLimitAccount(
                id: id, provider: p, name: name, email: email, plan: plan, status: st,
                releaseAt: releaseAtEpochMs.map { Date(timeIntervalSince1970: Double($0) / 1000) },
                note: note,
                windows: windows.map {
                    UsageLimitWindow(
                        id: $0.id, label: $0.label, usedPercent: $0.usedPercent,
                        resetsAt: $0.resetsAtEpochMs.map { Date(timeIntervalSince1970: Double($0) / 1000) },
                        windowDurationMins: $0.windowDurationMins.map(Double.init),
                        kind: $0.kind, restoresPercent: $0.restoresPercent.map(Double.init),
                        observedAt: $0.observedAtEpochMs.map { Date(timeIntervalSince1970: Double($0) / 1000) },
                        exhausted: $0.exhausted
                    )
                },
                resetCredits: resetCredits.map { UsageResetCredits(availableCount: Int($0.availableCount), expiresIn: $0.expiresIn, canManage: $0.canManage) },
                signedInLabels: signedInLabels.isEmpty && !machineLabel.isEmpty ? [machineLabel] : signedInLabels,
                sourceLabel: sourceLabel ?? (machineLabel.isEmpty ? nil : machineLabel),
                zeroSpendCap: zeroSpendCap,
                checkedAt: checkedAtEpochMs.map { Date(timeIntervalSince1970: Double($0) / 1000) }
            )
        }
    }
    private struct RustUsageLimitWindow: Decodable {
        let id: String; let label: String; let kind: String; let usedPercent: Double
        let resetsAtEpochMs: Int64?; let windowDurationMins: Int32?; let restoresPercent: Int32?
        let observedAtEpochMs: Int64?; let exhausted: Bool?
    }
    private struct RustUsageResetCredits: Decodable { let availableCount: Int32; let expiresIn: String?; let canManage: Bool }
    #endif
}

#if canImport(GoatClientCore)
private extension UsageMachineLedgerStatus {
    init(_ status: FfiMachineLedgerStatus) {
        self = switch status {
        case .reporting: .reporting
        case .unsupported: .unsupported
        case .unreachable: .offline
        }
    }
}

private extension UsageTotals {
    init(_ totals: FfiUsageFleetTotals) {
        self.init(
            totalTokens: Int(clamping: totals.totalTokens), costUsd: totals.costUsd, sessions: Int(totals.sessions),
            cachedInputTokens: Int(clamping: totals.cachedInputTokens), uncachedInputTokens: Int(clamping: totals.uncachedInputTokens),
            cacheCreationTokens: Int(clamping: totals.cacheCreationTokens), outputTokens: Int(clamping: totals.outputTokens),
            reasoningTokens: Int(clamping: totals.reasoningTokens), cacheSavingsUsd: totals.cacheSavingsUsd,
            unpricedShare: totals.unpricedShare, records: Int(totals.records)
        )
    }
}
#endif

enum UsageFleetLedgerQueryResult: Sendable {
    /// The answer of a hub, and the computers it names.
    case ready(rawJSON: String, nodeIDs: [String])
    case unsupported
    case failed
}

public enum UsagePeerLedgerQueryResult: Sendable, Equatable {
    case ready(UsageEnvironmentRecord)
    case unsupported
    case unreachable
    case failed
}

private enum UsageScopedLedgerCache {
    private static let maxEntriesPerClient = 32

    private final class EntryMapBox: NSObject {
        var entries: [String: (fetchedAt: Date, rawJSON: String)] = [:]
        var order: [String] = []

        func get(key: String, ttl: TimeInterval, now: Date) -> String? {
            guard let entry = entries[key] else { return nil }
            guard now.timeIntervalSince(entry.fetchedAt) < ttl else {
                entries.removeValue(forKey: key)
                order.removeAll { $0 == key }
                return nil
            }
            return entry.rawJSON
        }

        func set(key: String, rawJSON: String, now: Date) {
            if entries[key] != nil {
                order.removeAll { $0 == key }
            }
            entries[key] = (fetchedAt: now, rawJSON: rawJSON)
            order.append(key)
            while order.count > UsageScopedLedgerCache.maxEntriesPerClient {
                let evicted = order.removeFirst()
                entries.removeValue(forKey: evicted)
            }
        }

        func remove(key: String) {
            entries.removeValue(forKey: key)
            order.removeAll { $0 == key }
        }
    }

    private final class Store: @unchecked Sendable {
        private let lock = NSLock()
        private let entriesByClient = NSMapTable<LiveGoatCoreClient, EntryMapBox>.weakToStrongObjects()

        func get(client: LiveGoatCoreClient, key: String, ttl: TimeInterval) -> String? {
            let now = Date()
            return lock.withLock {
                entriesByClient.object(forKey: client)?.get(key: key, ttl: ttl, now: now)
            }
        }

        func set(client: LiveGoatCoreClient, key: String, rawJSON: String) {
            let now = Date()
            lock.withLock {
                let box = entriesByClient.object(forKey: client) ?? {
                    let created = EntryMapBox()
                    entriesByClient.setObject(created, forKey: client)
                    return created
                }()
                box.set(key: key, rawJSON: rawJSON, now: now)
            }
        }

        func remove(client: LiveGoatCoreClient, key: String) {
            lock.withLock {
                entriesByClient.object(forKey: client)?.remove(key: key)
            }
        }
    }

    private static let store = Store()

    static func get(client: LiveGoatCoreClient, scopeKey: String, ttl: TimeInterval) -> String? {
        store.get(client: client, key: scopeKey, ttl: ttl)
    }

    static func set(client: LiveGoatCoreClient, scopeKey: String, rawJSON: String) {
        store.set(client: client, key: scopeKey, rawJSON: rawJSON)
    }

    static func remove(client: LiveGoatCoreClient, scopeKey: String) {
        store.remove(client: client, key: scopeKey)
    }
}

extension LiveGoatCoreClient {
    static let usageLedgerCacheTTLSeconds: TimeInterval = 60.0
    /// RN `SCOPED_USAGE_LEDGER_TIMEOUT_MS` / `SCOPED_USAGE_LEDGER_REFRESH_TIMEOUT_MS` (`scopedUsageLedger.ts:16-20`).
    static let scopedUsageLedgerTimeoutMs: UInt64 = 25_000
    static let scopedUsageLedgerRefreshTimeoutMs: UInt64 = 30_000

    func pairedEnvironmentIDsSnapshot() -> Set<String> {
        lock.withLock { Set(pairedMachines.keys) }
    }

    /// Normalizes a fleet `usageLedgerScope` machine `nodeId` back to its directly paired
    /// `environmentID` when that node is locally paired (`P1-3`).
    func canonicalPairedEnvironmentID(forNodeID nodeID: String) -> String? {
        let trimmed = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let paired = lock.withLock({
            pairedMachines[trimmed]?.environmentID
                ?? pairedMachines.values.first(where: { $0.nodeID == trimmed })?.environmentID
        }) {
            return paired
        }
        return frames.catalog.transportEnvironmentID(forLocalNodeID: trimmed)
    }

    func liveUsageFleetPeers(excludingMachineIDs pairedEnvIDs: Set<String>) -> [UsagePeer] {
        let connected = Set(connectedEnvironmentIDs())
        guard !connected.isEmpty else { return [] }
        let pairedNodeIDs: Set<String> = lock.withLock {
            Set(pairedMachines.values.map(\.nodeID).filter { !$0.isEmpty })
        }
        var seen = Set<String>()
        var result: [UsagePeer] = []
        for peer in frames.catalog.liveFleetPeers(connectedTransports: connected) {
            guard !peer.isHidden, peer.isEnabled else { continue }
            let nodeID = peer.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !nodeID.isEmpty else { continue }
            if pairedEnvIDs.contains(nodeID) || pairedNodeIDs.contains(nodeID) { continue }
            if let pairedEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: nodeID),
               pairedEnvIDs.contains(pairedEnv) {
                continue
            }
            guard seen.insert(nodeID).inserted else { continue }
            let name = peer.label.trimmingCharacters(in: .whitespacesAndNewlines)
            result.append(UsagePeer(
                id: nodeID,
                name: name.isEmpty ? nodeID : name,
                viaEnvironmentID: peer.transportEnvironmentID,
                online: peer.isOnline
            ))
        }
        return result.sorted { lhs, rhs in
            if lhs.online != rhs.online { return lhs.online }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }

    func queryFleetUsageLedger(
        environmentID: String,
        hostLabel: String,
        window: UsageWindow,
        forceRefresh: Bool = false
    ) async -> UsageFleetLedgerQueryResult {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID) else { return .failed }
        let cacheKey = "fleet::\(envID)"
        do {
            let raw = try await scopedUsageLedgerJSON(environmentID: envID, cacheKey: cacheKey, params: ["fleet": true], forceRefresh: forceRefresh)
            #if canImport(GoatClientCore)
            if let raw {
                let answer = try GoatClientCore.usageParseScopedFleetPayload(
                    hubEnvironmentId: envID, hubLabel: hostLabel, rawJson: raw,
                    sinceDay: window.sinceDay, untilDay: window.untilDay, nowEpochMs: UsageRustBridge.epochMs()
                )
                switch answer.status {
                case .ready:
                    UsageScopedLedgerCache.set(client: self, scopeKey: cacheKey, rawJSON: raw)
                    return .ready(rawJSON: raw, nodeIDs: answer.machines.map(\.id))
                case .unsupported: return .unsupported
                case .failed: return .failed
                }
            }
            #endif
            return .failed
        } catch {
            return Self.isUnsupportedScopedUsageError(error) ? .unsupported : .failed
        }
    }

    func queryPeerUsageLedger(
        viaEnvironmentID: String,
        peer: UsagePeer,
        window: UsageWindow,
        forceRefresh: Bool = false
    ) async -> UsagePeerLedgerQueryResult {
        guard let envID = try? resolveEnvironmentID(explicit: viaEnvironmentID) else { return .failed }
        let cacheKey = "peer::\(envID)::\(peer.id)"
        let name = peer.name.isEmpty ? peer.id : peer.name
        do {
            let raw = try await scopedUsageLedgerJSON(
                environmentID: envID, cacheKey: cacheKey, params: ["machine": ["nodeId": peer.id, "name": name]], forceRefresh: forceRefresh
            )
            #if canImport(GoatClientCore)
            if let raw {
                let answer = try GoatClientCore.usageParsePeerScopedPayload(
                    peerNodeId: peer.id, peerName: name, rawJson: raw,
                    sinceDay: window.sinceDay, untilDay: window.untilDay, nowEpochMs: UsageRustBridge.epochMs()
                )
                switch answer.status {
                case .ready:
                    UsageScopedLedgerCache.set(client: self, scopeKey: cacheKey, rawJSON: raw)
                    return .ready(projectUsageEnvironmentRecord(rawJSON: raw, environmentID: peer.id, label: name, window: window))
                case .unsupported: return .unsupported
                case .unreachable: return .unreachable
                case .failed: return .failed
                }
            }
            #endif
            return .failed
        } catch {
            return Self.isUnsupportedScopedUsageError(error) ? .unsupported : .failed
        }
    }

    /// The answer kept for this scope, or a new one from the host.
    private func scopedUsageLedgerJSON(
        environmentID: String, cacheKey: String, params: [String: Any], forceRefresh: Bool
    ) async throws -> String? {
        var params = params
        if forceRefresh {
            UsageScopedLedgerCache.remove(client: self, scopeKey: cacheKey)
            params["refresh"] = true
        } else if let cached = UsageScopedLedgerCache.get(client: self, scopeKey: cacheKey, ttl: Self.usageLedgerCacheTTLSeconds) {
            return cached
        }
        return try await performCanonicalRPCWithStructuredError(
            environmentID: environmentID,
            method: "query_usage",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            timeoutMs: forceRefresh ? Self.scopedUsageLedgerRefreshTimeoutMs : Self.scopedUsageLedgerTimeoutMs
        )
    }

    private static func isUnsupportedScopedUsageError(_ error: any Error) -> Bool {
        if let structured = error as? LiveStructuredRPCError {
            let reason = structured.reason.lowercased()
            if ["unknown_frame", "not_available", "unsupported", "invalid_request", "bad_frame"].contains(reason) {
                return true
            }
            let msg = structured.message.lowercased()
            if msg.contains("unknown variant") || msg.contains("not supported") || msg.contains("not a valid client frame") {
                return true
            }
        }
        let desc = error.englishDescription.lowercased()
        return desc.contains("unknown_frame") || desc.contains("not_available") || desc.contains("unsupported")
    }

    func queryUsageLedgerRecord(
        environmentID: String, label: String, window: UsageWindow, forceRefresh: Bool = false
    ) async throws -> UsageEnvironmentRecord {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let raw = try await fetchRawUsageLedger(environmentID: envID, forceRefresh: forceRefresh)
        return projectUsageEnvironmentRecord(rawJSON: raw, environmentID: envID, label: label, window: window)
    }

    private func fetchRawUsageLedger(environmentID envID: String, forceRefresh: Bool) async throws -> String? {
        let now = Date()
        if !forceRefresh, let cached: String = lock.withLock({
            guard let entry = cachedUsageLedgerByEnv[envID],
                  now.timeIntervalSince(entry.fetchedAt) < Self.usageLedgerCacheTTLSeconds else { return nil }
            return entry.rawJSON
        }) {
            return cached
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "query_usage",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["refresh": forceRefresh])
        )
        if let raw { lock.withLock { cachedUsageLedgerByEnv[envID] = (fetchedAt: Date(), rawJSON: raw) } }
        return raw
    }

    private func projectUsageEnvironmentRecord(
        rawJSON raw: String?, environmentID envID: String, label: String, window: UsageWindow
    ) -> UsageEnvironmentRecord {
        let hubEnabled = frames.botSettings.snapshot(for: envID).fleetHomeNodeID != nil
        var limits = frames.providerAccountsStore.usageLimits(for: envID, machineLabel: label)
        var record = UsageEnvironmentRecord(id: envID, label: label, enabled: true, connected: true, hubEnabled: hubEnabled)
        #if canImport(GoatClientCore)
        if let raw, let ledger = UsageRustBridge.ledger(environmentID: envID, label: label, rawJSON: raw, window: window) {
            limits = Self.mergeUsageLimits(primary: ledger.limitAccounts(machineLabel: label), fallback: limits)
            record.hasSummary = ledger.hasSummary
            record.totals = ledger.totals
            record.providers = ledger.providers
            record.models = ledger.models
            record.daily = ledger.daily
            record.hourly = ledger.hourly
        }
        #endif
        record.limits = Self.hydrateResetCreditContext(
            limits, environmentID: envID, connected: true, supportsResetCredits: supportsResetCredits(environmentID: envID)
        )
        record.hasSummary = record.hasSummary || !record.limits.isEmpty
        return record
    }

    static func mapUsageProviderKind(_ raw: String?) -> UsageProviderKind? { UsageRustBridge.normalizeProviderKind(raw) }

    static func mergeUsageLimits(primary: [UsageLimitAccount], fallback: [UsageLimitAccount]) -> [UsageLimitAccount] {
        var seen = Set(primary.map(\.id))
        return primary + fallback.filter { seen.insert($0.id).inserted }
    }
}
