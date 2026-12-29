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

/// Thread-safe Rust `UsageAndQueueOpsHandle` facade (`MIG-15`) owning ledger projection,
/// provider alias normalization, reset countdown math, and widget deep-link sanitization.
public final class UsageRustBridge: @unchecked Sendable {
    public static let shared = UsageRustBridge()
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.UsageAndQueueOpsHandle()
    #endif

    public init() {}

    public static func normalizeProviderKind(_ raw: String?) -> UsageProviderKind? {
        guard let raw else { return nil }
        #if canImport(GoatClientCore)
        return GoatClientCore.usageNormalizeProviderKind(raw: raw).flatMap(UsageProviderKind.init(rawValue:))
        #else
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "codex", "openai", "openai-codex", "openai_codex": return .codex
        case "claude", "claude_code", "claude-code", "claudeagent", "claude-agent", "claude_agent", "anthropic": return .claude
        case "grok", "grok_build", "grok-build", "xai": return .grok
        case "cursor": return .cursor
        case "opencode", "open_code", "open-code": return .opencode
        case "antigravity", "gemini", "google": return .antigravity
        case "pi": return .pi
        case "omo": return .omo
        case "muse", "muse_code", "muse-code": return .muse
        default: return UsageProviderKind(rawValue: raw.lowercased())
        }
        #endif
    }

    public static func sanitizeWidgetDeepLink(_ url: String) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.usageSanitizeWidgetDeepLink(url: url)
        #else
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        let lower = trimmed.lowercased()
        let allowed = ["goat2://", "goat2-native://", "goat2-native-dev://", "goat2-dev://", "goat2-preview://"]
        return allowed.contains(where: { lower.hasPrefix($0) }) ? trimmed : ""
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
        let targetMs: Int64? = resetsAtEpochMs ?? resetsAtRfc3339.flatMap { RFC3339FastParser.parseDate($0).map { Int64(saturating: $0.timeIntervalSince1970 * 1000) } }
        guard let targetMs else { return nil }
        let clampedNow = observedAtEpochMs.map { max(nowEpochMs, $0) } ?? nowEpochMs
        let delay = max(0, targetMs - clampedNow)
        let dur = UsageFormatting.formatDuration(Double(delay))
        let suffix = delay <= 0 ? "↻ 0m" : (delay < 60_000 ? "↻ <1m" : "↻ \(dur)")
        let evenPace: Int? = windowDurationMins.flatMap { mins in
            guard mins > 0 else { return nil }
            let frac = Double(targetMs - clampedNow) / (Double(mins) * 60_000.0)
            guard frac.isFinite else { return nil }
            return Int((min(1, max(0, frac)) * 100).rounded())
        }
        return UsageResetCountdownProjection(
            delayMs: delay,
            isExpired: delay <= 0,
            durationLabel: dur,
            quotaResetSuffix: suffix,
            evenPaceRemainingPct: evenPace
        )
        #endif
    }

    #if canImport(GoatClientCore)
    func projectEnvironmentUsageRecord(
        environmentID: String,
        label: String,
        rawLedgerJSON: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Int64,
        hubEnabled: Bool,
        fallbackLimits: [UsageLimitAccount],
        supportsResetCredits: Bool
    ) -> UsageEnvironmentRecord? {
        guard let envelope = try? handle.recordEnvironmentUsageJson(
            environmentId: environmentID,
            label: label,
            rawLedgerJson: rawLedgerJSON,
            sinceDay: sinceDay,
            untilDay: untilDay,
            nowEpochMs: nowEpochMs,
            fallbackLimitsJson: nil
        ),
              let data = envelope.payloadJson.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(RustUsageEnvelope.self, from: data) else {
            return nil
        }
        let d = decoded.data
        let inlineLimits = d.limits.compactMap { $0.toModel(machineLabel: label) }
        let mergedLimits = LiveGoatCoreClient.hydrateResetCreditContext(
            LiveGoatCoreClient.mergeUsageLimits(primary: inlineLimits, fallback: fallbackLimits),
            environmentID: environmentID,
            connected: true,
            supportsResetCredits: supportsResetCredits
        )
        let totals = UsageTotals(
            totalTokens: Int(clamping: d.totals.totalTokens),
            costUsd: d.totals.costUsd,
            sessions: Int(d.totals.sessions),
            cachedInputTokens: Int(clamping: d.totals.cachedInputTokens),
            uncachedInputTokens: Int(clamping: d.totals.uncachedInputTokens),
            cacheCreationTokens: Int(clamping: d.totals.cacheCreationTokens),
            outputTokens: Int(clamping: d.totals.outputTokens),
            reasoningTokens: Int(clamping: d.totals.reasoningTokens),
            cacheSavingsUsd: d.totals.cacheSavingsUsd,
            unpricedShare: d.totals.unpricedShare,
            records: Int(d.totals.records)
        )
        let providers = d.providers.compactMap { row -> UsageProviderAmount? in
            guard let p = UsageProviderKind(rawValue: row.provider) else { return nil }
            return UsageProviderAmount(provider: p, totalTokens: Int(clamping: row.totalTokens), costUsd: row.costUsd)
        }
        let models = d.models.compactMap { row -> UsageModelRow? in
            guard let p = UsageProviderKind(rawValue: row.provider) else { return nil }
            return UsageModelRow(id: row.id, provider: p, model: row.model, totalTokens: Int(clamping: row.totalTokens), costUsd: row.costUsd)
        }
        let mapBuckets: ([RustUsageBucket]) -> [UsageBucket] = { rows in
            rows.map { b in
                UsageBucket(
                    key: b.key, totalTokens: Int(clamping: b.totalTokens), costUsd: b.costUsd,
                    sessions: Int(b.sessions),
                    byProvider: b.byProvider.compactMap { p in
                        UsageProviderKind(rawValue: p.provider).map {
                            UsageProviderAmount(provider: $0, totalTokens: Int(clamping: p.totalTokens), costUsd: p.costUsd)
                        }
                    }
                )
            }
        }
        let daily = mapBuckets(d.daily)
        let hourly = mapBuckets(d.hourly)
        return UsageEnvironmentRecord(
            id: environmentID, label: label, enabled: true, connected: true, hubEnabled: hubEnabled,
            hasSummary: d.hasSummary || totals.totalTokens > 0 || !daily.isEmpty || !providers.isEmpty || !mergedLimits.isEmpty,
            daily: daily, hourly: hourly, totals: totals, providers: providers, models: models, limits: mergedLimits
        )
    }

    private struct RustUsageEnvelope: Decodable { let data: RustUsageEnvSummary }
    private struct RustUsageEnvSummary: Decodable {
        let hasSummary: Bool
        let totals: RustUsageTotals
        let providers: [RustUsageProviderAmount]
        let models: [RustUsageModelRow]
        let daily: [RustUsageBucket]
        let hourly: [RustUsageBucket]
        let limits: [RustUsageLimitAccount]
    }
    private struct RustUsageTotals: Decodable {
        let totalTokens: Int64; let costUsd: Double; let sessions: Int32
        let cachedInputTokens: Int64; let uncachedInputTokens: Int64; let cacheCreationTokens: Int64
        let outputTokens: Int64; let reasoningTokens: Int64; let cacheSavingsUsd: Double
        let unpricedShare: Double; let records: Int32
    }
    private struct RustUsageProviderAmount: Decodable { let provider: String; let totalTokens: Int64; let costUsd: Double }
    private struct RustUsageModelRow: Decodable { let id: String; let provider: String; let model: String; let totalTokens: Int64; let costUsd: Double }
    private struct RustUsageBucket: Decodable { let key: String; let totalTokens: Int64; let costUsd: Double; let sessions: Int32; let byProvider: [RustUsageProviderAmount] }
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

enum UsageFleetLedgerQueryResult: Sendable {
    case ready(record: UsageEnvironmentRecord, machines: [UsageMachineLedgerRow], omittedMachines: Int)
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
        guard let envID = try? resolveEnvironmentID(explicit: environmentID) else {
            return .failed
        }
        let cacheKey = "fleet::\(envID)"
        let raw: String?
        if !forceRefresh,
           let cached = UsageScopedLedgerCache.get(client: self, scopeKey: cacheKey, ttl: Self.usageLedgerCacheTTLSeconds) {
            raw = cached
        } else {
            if forceRefresh {
                UsageScopedLedgerCache.remove(client: self, scopeKey: cacheKey)
            }
            var params: [String: Any] = ["fleet": true]
            if forceRefresh { params["refresh"] = true }
            do {
                raw = try await performCanonicalRPCWithStructuredError(
                    environmentID: envID,
                    method: "query_usage",
                    paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                    timeoutMs: forceRefresh ? Self.scopedUsageLedgerRefreshTimeoutMs : Self.scopedUsageLedgerTimeoutMs
                )
            } catch {
                return Self.isUnsupportedScopedUsageError(error) ? .unsupported : .failed
            }
        }
        guard let raw,
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            return .failed
        }
        let hasValidLedger = Self.isValidUsageLedgerObject(root["usageLedger"] as? [String: Any])
        guard let scopeObj = root["usageLedgerScope"] as? [String: Any] else {
            // RN `usageLedger.ts:109`: a valid `usageLedger` without `usageLedgerScope` came from an older
            // host that dropped `fleet: true` and answered with its own ledger -> `.unsupported`;
            // a malformed/empty payload without either is `.failed`.
            return hasValidLedger ? .unsupported : .failed
        }
        guard hasValidLedger,
              let machines = Self.parseUsageLedgerScopeMachines(scopeObj, window: window),
              let omittedMachines = Self.parseUsageLedgerScopeOmittedMachines(scopeObj) else {
            return .failed
        }
        UsageScopedLedgerCache.set(client: self, scopeKey: cacheKey, rawJSON: raw)
        let record = projectUsageEnvironmentRecord(
            rawJSON: raw,
            environmentID: envID,
            label: hostLabel,
            window: window
        )
        return .ready(record: record, machines: machines, omittedMachines: omittedMachines)
    }

    func queryPeerUsageLedger(
        viaEnvironmentID: String,
        peer: UsagePeer,
        window: UsageWindow,
        forceRefresh: Bool = false
    ) async -> UsagePeerLedgerQueryResult {
        guard let envID = try? resolveEnvironmentID(explicit: viaEnvironmentID) else {
            return .failed
        }
        let cacheKey = "peer::\(envID)::\(peer.id)"
        let raw: String?
        if !forceRefresh,
           let cached = UsageScopedLedgerCache.get(client: self, scopeKey: cacheKey, ttl: Self.usageLedgerCacheTTLSeconds) {
            raw = cached
        } else {
            if forceRefresh {
                UsageScopedLedgerCache.remove(client: self, scopeKey: cacheKey)
            }
            var params: [String: Any] = [
                "machine": [
                    "nodeId": peer.id,
                    "name": peer.name.isEmpty ? peer.id : peer.name,
                ],
            ]
            if forceRefresh { params["refresh"] = true }
            do {
                raw = try await performCanonicalRPCWithStructuredError(
                    environmentID: envID,
                    method: "query_usage",
                    paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                    timeoutMs: forceRefresh ? Self.scopedUsageLedgerRefreshTimeoutMs : Self.scopedUsageLedgerTimeoutMs
                )
            } catch {
                return Self.isUnsupportedScopedUsageError(error) ? .unsupported : .failed
            }
        }
        guard let raw,
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            return .failed
        }
        let hasValidLedger = Self.isValidUsageLedgerObject(root["usageLedger"] as? [String: Any])
        guard let scopeObj = root["usageLedgerScope"] as? [String: Any] else {
            return hasValidLedger ? .unsupported : .failed
        }
        guard hasValidLedger,
              let machines = Self.parseUsageLedgerScopeMachines(scopeObj, window: window),
              Self.parseUsageLedgerScopeOmittedMachines(scopeObj) != nil else {
            return .failed
        }
        // P0-5: Require the target peer's machine report to be `.reporting` — never cache or render
        // a zeroed empty ledger when the host reported `status: "unreachable"` or `"unsupported"`.
        let matched = machines.first(where: { $0.id == peer.id }) ?? (machines.count == 1 ? machines.first : nil)
        guard let matched else {
            return .failed
        }
        switch matched.status {
        case .reporting:
            UsageScopedLedgerCache.set(client: self, scopeKey: cacheKey, rawJSON: raw)
            let record = projectUsageEnvironmentRecord(
                rawJSON: raw,
                environmentID: peer.id,
                label: peer.name.isEmpty ? peer.id : peer.name,
                window: window
            )
            return .ready(record)
        case .unsupported:
            return .unsupported
        case .offline:
            return .unreachable
        }
    }

    private static func isValidUsageLedgerObject(_ ledger: [String: Any]?) -> Bool {
        guard let ledger else { return false }
        return ledger["today"] is [String: Any]
            && ledger["week7d"] is [String: Any]
            && ledger["month30d"] is [String: Any]
            && ledger["all"] is [String: Any]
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

    /// Parses `usageLedgerScope.omittedMachines` (`crates/goat2-contracts/src/usage.rs:871`,
    /// `packages/goat2-client/src/usageLedger.ts:104-106`): defaults absent/null to `0`, rejects booleans and negative values.
    static func parseUsageLedgerScopeOmittedMachines(_ scopeObj: [String: Any]) -> Int? {
        guard let raw = scopeObj["omittedMachines"], !(raw is NSNull) else { return 0 }
        if let num = raw as? NSNumber {
            if CFGetTypeID(num) == CFBooleanGetTypeID() { return nil }
            let d = num.doubleValue
            guard d.isFinite, d >= 0, d.rounded() == d else { return nil }
            return Int(clamping: num.int64Value)
        }
        if let intVal = raw as? Int { return intVal >= 0 ? intVal : nil }
        if let uintVal = raw as? UInt64 { return Int(clamping: uintVal) }
        return nil
    }

    static func parseUsageLedgerScopeMachines(
        _ scopeObj: [String: Any],
        window: UsageWindow
    ) -> [UsageMachineLedgerRow]? {
        guard let rawMachines = scopeObj["machines"] as? [[String: Any]] else {
            return nil
        }
        let windowKey = selectUsageWindowKey(window: window)
        return rawMachines.compactMap { entry -> UsageMachineLedgerRow? in
            guard let machine = entry["machine"] as? [String: Any],
                  let nodeID = (machine["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !nodeID.isEmpty else {
                return nil
            }
            let name = (machine["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedName = (name?.isEmpty == false ? name! : nodeID)
            let rawStatus = ((entry["status"] as? String) ?? "offline").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let status: UsageMachineLedgerStatus = switch rawStatus {
            case "reporting", "ok", "online", "ready": .reporting
            case "unsupported", "outdated": .unsupported
            default: .offline
            }
            // P1-6: Strictly match the requested window key (never fall back `quarter90d` to `all`).
            let totalsMap = entry["totals"] as? [String: Any]
            let agg = totalsMap?[windowKey] as? [String: Any]
            let totals = status == .reporting ? agg.map { parseUsageTotals($0, sessionCount: 0) } : nil
            return UsageMachineLedgerRow(
                id: nodeID,
                name: resolvedName,
                status: status,
                totals: totals
            )
        }
    }

    private static func selectUsageWindowKey(window: UsageWindow) -> String {
        if window.sinceDay == usageAllTimeSinceDay { return "all" }
        if window.sinceDay == window.untilDay { return "today" }
        let span: Int = {
            guard let s = RFC3339FastParser.parseYMDToEpochDays(window.sinceDay),
                  let u = RFC3339FastParser.parseYMDToEpochDays(window.untilDay) else { return 30 }
            return max(1, Int(u - s) + 1)
        }()
        if span <= 7 { return "week7d" }
        if span <= 31 { return "month30d" }
        if span <= 92 { return "quarter90d" }
        return "all"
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
        let providerLimits = frames.providerAccountsStore.usageLimits(for: envID, machineLabel: label)
        #if canImport(GoatClientCore)
        if let raw, let rustRecord = UsageRustBridge.shared.projectEnvironmentUsageRecord(
            environmentID: envID, label: label, rawLedgerJSON: raw,
            sinceDay: window.sinceDay, untilDay: window.untilDay,
            nowEpochMs: Int64(Date().timeIntervalSince1970 * 1000),
            hubEnabled: hubEnabled, fallbackLimits: providerLimits,
            supportsResetCredits: supportsResetCredits(environmentID: envID)
        ) {
            return rustRecord
        }
        #endif
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let ledger = (root["usageLedger"] as? [String: Any]) ?? root
        let bucket = Self.selectUsageBucket(from: ledger, window: window)
        let totals = Self.parseUsageTotals(bucket["totals"] as? [String: Any], sessionCount: ((bucket["bySession"] as? [[String: Any]]) ?? []).count)
        let providers = Self.parseUsageProviders(bucket["byProvider"] as? [[String: Any]])
        let models = Self.parseUsageModels(bucket["byModel"] as? [[String: Any]])
        let daily = Self.parseUsageBuckets(bucket["byDay"] as? [[String: Any]], keyField: "day", range: (window.sinceDay, window.untilDay))
        let hourly = Self.parseUsageBuckets(((ledger["today"] as? [String: Any]) ?? bucket)["byHour"] as? [[String: Any]], keyField: "hour", range: nil)
        let inlineLimits = Self.parseUsageLimits(
            (ledger["limits"] as? [[String: Any]]) ?? (root["limits"] as? [[String: Any]]) ?? (ledger["providerLimits"] as? [[String: Any]]),
            machineLabel: label
        )
        let limits = Self.hydrateResetCreditContext(
            Self.mergeUsageLimits(primary: inlineLimits, fallback: providerLimits),
            environmentID: envID,
            connected: true,
            supportsResetCredits: supportsResetCredits(environmentID: envID)
        )
        return UsageEnvironmentRecord(
            id: envID, label: label, enabled: true, connected: true, hubEnabled: hubEnabled,
            hasSummary: totals.totalTokens > 0 || !daily.isEmpty || !providers.isEmpty || !limits.isEmpty,
            daily: daily, hourly: hourly, totals: totals, providers: providers, models: models, limits: limits
        )
    }

    static func mapUsageProviderKind(_ raw: String?) -> UsageProviderKind? { UsageRustBridge.normalizeProviderKind(raw) }

    static func mergeUsageLimits(primary: [UsageLimitAccount], fallback: [UsageLimitAccount]) -> [UsageLimitAccount] {
        var seen = Set(primary.map(\.id))
        return primary + fallback.filter { seen.insert($0.id).inserted }
    }

    private static func selectUsageBucket(from ledger: [String: Any], window: UsageWindow) -> [String: Any] {
        if window.sinceDay == usageAllTimeSinceDay, let all = ledger["all"] as? [String: Any] { return all }
        if window.sinceDay == window.untilDay, let today = ledger["today"] as? [String: Any] { return today }
        let span: Int = {
            guard let s = RFC3339FastParser.parseYMDToEpochDays(window.sinceDay),
                  let u = RFC3339FastParser.parseYMDToEpochDays(window.untilDay) else { return 30 }
            return max(1, Int(u - s) + 1)
        }()
        if span <= 7, let w = ledger["week7d"] as? [String: Any] { return w }
        if span <= 31, let m = ledger["month30d"] as? [String: Any] { return m }
        if span <= 92, let q = ledger["quarter90d"] as? [String: Any] { return q }
        return (ledger["all"] as? [String: Any]) ?? (ledger["month30d"] as? [String: Any])
            ?? (ledger["week7d"] as? [String: Any]) ?? (ledger["today"] as? [String: Any]) ?? ledger
    }

    /// No more than a number that every client can hold exactly, so that the sums of many rows and computers stay in range.
    private static func intValue(_ v: Any?) -> Int {
        let value = (v as? Int) ?? (v as? UInt64).map(Int.init(clamping:)) ?? (v as? NSNumber)?.intValue ?? 0
        let largest = Int(LiveGoatCoreClientProjections.maxSafeWireInteger)
        return min(largest, max(-largest, value))
    }
    private static func doubleValue(_ v: Any?) -> Double { (v as? Double) ?? (v as? NSNumber)?.doubleValue ?? 0 }
    private static func aggCost(_ agg: [String: Any]) -> Double {
        let eff = doubleValue(agg["effectiveCostUsd"])
        return eff > 0 ? eff : doubleValue(agg["estimatedCostUsd"])
    }

    private static func parseUsageTotals(_ agg: [String: Any]?, sessionCount: Int) -> UsageTotals {
        guard let agg else { return .zero }
        let events = intValue(agg["eventCount"])
        return UsageTotals(
            totalTokens: intValue(agg["totalTokens"]), costUsd: aggCost(agg), sessions: sessionCount,
            cachedInputTokens: intValue(agg["cacheReadTokens"]), uncachedInputTokens: intValue(agg["inputTokens"]),
            cacheCreationTokens: intValue(agg["cacheWriteTokens"]), outputTokens: intValue(agg["outputTokens"]),
            reasoningTokens: intValue(agg["reasoningTokens"]), cacheSavingsUsd: 0,
            unpricedShare: events > 0 ? Double(intValue(agg["unpricedEventCount"])) / Double(events) : 0,
            records: events
        )
    }

    private static func parseUsageProviders(_ rows: [[String: Any]]?) -> [UsageProviderAmount] {
        (rows ?? []).compactMap { row in
            guard let p = mapUsageProviderKind(row["provider"] as? String), let agg = row["aggregate"] as? [String: Any] else { return nil }
            return UsageProviderAmount(provider: p, totalTokens: intValue(agg["totalTokens"]), costUsd: aggCost(agg))
        }
    }

    private static func parseUsageModels(_ rows: [[String: Any]]?) -> [UsageModelRow] {
        (rows ?? []).compactMap { row in
            guard let p = mapUsageProviderKind(row["provider"] as? String),
                  let m = row["model"] as? String, !m.isEmpty,
                  let agg = row["aggregate"] as? [String: Any] else { return nil }
            return UsageModelRow(id: "\(p.rawValue):\(m)", provider: p, model: m, totalTokens: intValue(agg["totalTokens"]), costUsd: aggCost(agg))
        }
    }

    private static func parseUsageBuckets(_ rows: [[String: Any]]?, keyField: String, range: (String, String)?) -> [UsageBucket] {
        var grouped: [String: (Int, Double, Int, [UsageProviderAmount])] = [:]
        for row in rows ?? [] {
            guard let rawKey = row[keyField] as? String, let agg = row["aggregate"] as? [String: Any] else { continue }
            if let range, rawKey < range.0 || rawKey > range.1 { continue }
            let key = keyField == "hour" && !rawKey.contains(":") ? "\(rawKey):00:00.000Z" : rawKey
            let tokens = intValue(agg["totalTokens"]); let cost = aggCost(agg); let sessions = intValue(row["sessionCount"])
            var cur = grouped[key] ?? (0, 0, 0, [])
            cur.0 += tokens; cur.1 += cost; cur.2 += sessions
            if let p = mapUsageProviderKind(row["provider"] as? String) {
                cur.3.append(UsageProviderAmount(provider: p, totalTokens: tokens, costUsd: cost))
            }
            grouped[key] = cur
        }
        return grouped.keys.sorted().map { k in let v = grouped[k]!; return UsageBucket(key: k, totalTokens: v.0, costUsd: v.1, sessions: v.2, byProvider: v.3.summedByProvider()) }
    }

    private static func parseUsageLimits(_ rows: [[String: Any]]?, machineLabel: String) -> [UsageLimitAccount] {
        (rows ?? []).compactMap { row in
            guard let p = mapUsageProviderKind((row["provider"] as? String) ?? (row["driver"] as? String) ?? (row["providerInstanceId"] as? String)) else { return nil }
            let id = (row["accountKey"] as? String) ?? (row["id"] as? String) ?? (row["providerInstanceId"] as? String) ?? p.rawValue
            let name = ((row["name"] as? String) ?? (row["displayName"] as? String) ?? p.label).trimmingCharacters(in: .whitespacesAndNewlines)
            let windows: [UsageLimitWindow] = ((row["windows"] as? [[String: Any]]) ?? []).compactMap { w in
                guard let wid = w["id"] as? String, !wid.isEmpty, let wl = w["label"] as? String, !wl.isEmpty else { return nil }
                return UsageLimitWindow(
                    id: wid, label: wl, usedPercent: min(100, max(0, doubleValue(w["usedPercent"]))),
                    resetsAt: RFC3339FastParser.parseDate(w["resetsAt"] as? String),
                    windowDurationMins: (w["windowDurationMins"] as? NSNumber)?.doubleValue, kind: w["kind"] as? String,
                    restoresPercent: (w["restoresPercent"] as? NSNumber)?.doubleValue,
                    observedAt: RFC3339FastParser.parseDate(w["observedAt"] as? String), exhausted: w["exhausted"] as? Bool
                )
            }
            let exhaustedAny = windows.contains { $0.exhausted == true || $0.usedPercent >= 100 }
            let status: UsageLimitStatus = switch (row["status"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "ready", "ok", "available": exhaustedAny ? .blocked : .ready
            case "blocked", "exhausted", "limited": .blocked
            case "paused": .paused
            case "reauth", "unauthenticated": .reauth
            default: windows.isEmpty ? .unknown : (exhaustedAny ? .blocked : .ready)
            }
            let rc = Self.parseResetCreditsWire(
                row["resetCredits"] as? [String: Any],
                environmentID: nil,
                providerInstanceID: (row["providerInstanceId"] as? String) ?? id,
                canManage: true
            )
            return UsageLimitAccount(
                id: id, provider: p, name: name.isEmpty ? p.label : name,
                email: (row["accountLabel"] as? String) ?? (row["email"] as? String), plan: row["plan"] as? String,
                status: status, releaseAt: RFC3339FastParser.parseDate(row["releaseAt"] as? String),
                note: (row["note"] as? String) ?? (row["statusDetail"] as? String), windows: windows, resetCredits: rc,
                signedInLabels: machineLabel.isEmpty ? [] : [machineLabel],
                sourceLabel: machineLabel.isEmpty ? nil : machineLabel,
                zeroSpendCap: row["zeroSpendCap"] as? Bool, checkedAt: RFC3339FastParser.parseDate(row["checkedAt"] as? String)
            )
        }
    }
}
