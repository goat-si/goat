import Foundation

/// Live `query_usage` RPC binding on `LiveGoatCoreClient` powering `ClientUsageService`
/// (Settings > Usage) with real token/cost/provider/model/daily/hourly telemetry instead of empty zeros.
extension LiveGoatCoreClient {
    static let usageLedgerCacheTTLSeconds: TimeInterval = 60.0

    func queryUsageLedgerRecord(
        environmentID: String,
        label: String,
        window: UsageWindow,
        forceRefresh: Bool = false
    ) async throws -> UsageEnvironmentRecord {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let raw = try await fetchRawUsageLedger(environmentID: envID, forceRefresh: forceRefresh)
        return projectUsageEnvironmentRecord(
            rawJSON: raw,
            environmentID: envID,
            label: label,
            window: window
        )
    }

    private func fetchRawUsageLedger(environmentID envID: String, forceRefresh: Bool) async throws -> String? {
        let now = Date()
        if !forceRefresh {
            let cached: String? = lock.withLock {
                guard let entry = cachedUsageLedgerByEnv[envID],
                      now.timeIntervalSince(entry.fetchedAt) < Self.usageLedgerCacheTTLSeconds else {
                    return nil
                }
                return entry.rawJSON
            }
            if let cached {
                return cached
            }
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "query_usage",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["refresh": forceRefresh])
        )
        if let raw {
            lock.withLock {
                cachedUsageLedgerByEnv[envID] = (fetchedAt: Date(), rawJSON: raw)
            }
        }
        return raw
    }

    private func projectUsageEnvironmentRecord(
        rawJSON raw: String?,
        environmentID envID: String,
        label: String,
        window: UsageWindow
    ) -> UsageEnvironmentRecord {
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let ledger = (root["usageLedger"] as? [String: Any]) ?? root
        let bucket = Self.selectUsageBucket(from: ledger, window: window)
        let totals = Self.parseUsageTotals(bucket["totals"] as? [String: Any], sessionCount: ((bucket["bySession"] as? [[String: Any]]) ?? []).count)
        let providers = Self.parseUsageProviders(bucket["byProvider"] as? [[String: Any]])
        let models = Self.parseUsageModels(bucket["byModel"] as? [[String: Any]])
        let daily = Self.parseUsageDaily(bucket["byDay"] as? [[String: Any]], window: window)
        let todayBucket = (ledger["today"] as? [String: Any]) ?? bucket
        let hourly = Self.parseUsageHourly(todayBucket["byHour"] as? [[String: Any]])
        let hubEnabled = frames.botSettings.snapshot(for: envID).fleetHomeNodeID != nil
        let providerLimits = frames.providerAccountsStore.usageLimits(for: envID, machineLabel: label)
        let inlineLimits = Self.parseUsageLimits(
            (ledger["limits"] as? [[String: Any]])
                ?? (root["limits"] as? [[String: Any]])
                ?? (ledger["providerLimits"] as? [[String: Any]]),
            machineLabel: label
        )
        let limits = Self.mergeUsageLimits(primary: inlineLimits, fallback: providerLimits)
        return UsageEnvironmentRecord(
            id: envID,
            label: label,
            enabled: true,
            connected: true,
            hubEnabled: hubEnabled,
            hasSummary: totals.totalTokens > 0 || !daily.isEmpty || !providers.isEmpty || !limits.isEmpty,
            daily: daily,
            hourly: hourly,
            totals: totals,
            providers: providers,
            models: models,
            limits: limits
        )
    }

    static func mapUsageProviderKind(_ raw: String?) -> UsageProviderKind? {
        mapProvider(raw)
    }

    private static func mergeUsageLimits(
        primary: [UsageLimitAccount],
        fallback: [UsageLimitAccount]
    ) -> [UsageLimitAccount] {
        var result = primary
        var seen = Set(primary.map(\.id))
        for item in fallback where seen.insert(item.id).inserted {
            result.append(item)
        }
        return result
    }

    private static func parseUsageLimits(
        _ rows: [[String: Any]]?,
        machineLabel: String
    ) -> [UsageLimitAccount] {
        func parseDate(_ raw: Any?) -> Date? {
            RFC3339FastParser.parseDate(raw as? String)
        }
        return (rows ?? []).compactMap { row -> UsageLimitAccount? in
            guard let provider = mapProvider((row["provider"] as? String) ?? (row["driver"] as? String) ?? (row["providerInstanceId"] as? String)) else {
                return nil
            }
            let id = (row["accountKey"] as? String)
                ?? (row["id"] as? String)
                ?? (row["providerInstanceId"] as? String)
                ?? provider.rawValue
            let name = ((row["name"] as? String) ?? (row["displayName"] as? String) ?? provider.label)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let rawWindows = (row["windows"] as? [[String: Any]]) ?? []
            let windows: [UsageLimitWindow] = rawWindows.compactMap { w in
                guard let wid = w["id"] as? String, !wid.isEmpty,
                      let wlabel = w["label"] as? String, !wlabel.isEmpty else { return nil }
                let used = min(100, max(0, doubleValue(w["usedPercent"])))
                return UsageLimitWindow(
                    id: wid,
                    label: wlabel,
                    usedPercent: used,
                    resetsAt: parseDate(w["resetsAt"]),
                    windowDurationMins: (w["windowDurationMins"] as? NSNumber)?.doubleValue,
                    kind: w["kind"] as? String,
                    restoresPercent: (w["restoresPercent"] as? NSNumber)?.doubleValue,
                    observedAt: parseDate(w["observedAt"]),
                    exhausted: w["exhausted"] as? Bool
                )
            }
            let statusRaw = (row["status"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let status: UsageLimitStatus = switch statusRaw {
            case "ready", "ok", "available":
                windows.contains(where: { $0.exhausted == true || $0.usedPercent >= 100 }) ? .blocked : .ready
            case "blocked", "exhausted", "limited": .blocked
            case "paused": .paused
            case "reauth", "unauthenticated": .reauth
            default:
                windows.isEmpty ? .unknown : (windows.contains(where: { $0.exhausted == true || $0.usedPercent >= 100 }) ? .blocked : .ready)
            }
            let resetCredits: UsageResetCredits? = (row["resetCredits"] as? [String: Any]).map { rc in
                UsageResetCredits(
                    availableCount: max(0, intValue(rc["availableCount"])),
                    expiresIn: rc["expiresIn"] as? String,
                    canManage: false
                )
            }
            return UsageLimitAccount(
                id: id,
                provider: provider,
                name: name.isEmpty ? provider.label : name,
                email: (row["accountLabel"] as? String) ?? (row["email"] as? String),
                plan: row["plan"] as? String,
                status: status,
                releaseAt: parseDate(row["releaseAt"]),
                note: (row["note"] as? String) ?? (row["statusDetail"] as? String),
                windows: windows,
                resetCredits: resetCredits,
                signedInLabels: machineLabel.isEmpty ? [] : [machineLabel],
                sourceLabel: machineLabel.isEmpty ? nil : machineLabel,
                zeroSpendCap: row["zeroSpendCap"] as? Bool,
                checkedAt: parseDate(row["checkedAt"])
            )
        }
    }

    private static func selectUsageBucket(from ledger: [String: Any], window: UsageWindow) -> [String: Any] {
        if window.sinceDay == usageAllTimeSinceDay, let all = ledger["all"] as? [String: Any] {
            return all
        }
        if window.sinceDay == window.untilDay, let today = ledger["today"] as? [String: Any] {
            return today
        }
        let span = daySpan(since: window.sinceDay, until: window.untilDay)
        if span <= 7, let w = ledger["week7d"] as? [String: Any] { return w }
        if span <= 31, let m = ledger["month30d"] as? [String: Any] { return m }
        if span <= 92, let q = ledger["quarter90d"] as? [String: Any] { return q }
        return (ledger["all"] as? [String: Any])
            ?? (ledger["month30d"] as? [String: Any])
            ?? (ledger["week7d"] as? [String: Any])
            ?? (ledger["today"] as? [String: Any])
            ?? ledger
    }

    private static func daySpan(since: String, until: String) -> Int {
        guard let s = RFC3339FastParser.parseYMDToEpochDays(since),
              let u = RFC3339FastParser.parseYMDToEpochDays(until) else {
            return 30
        }
        return max(1, Int(u - s) + 1)
    }

    private static func mapProvider(_ raw: String?) -> UsageProviderKind? {
        guard let raw else { return nil }
        switch raw.lowercased() {
        case "codex", "openai": return .codex
        case "claude", "claude_code", "anthropic": return .claude
        case "grok", "grok_build": return .grok
        case "cursor": return .cursor
        case "opencode": return .opencode
        case "antigravity", "gemini": return .antigravity
        case "pi": return .pi
        case "omo": return .omo
        case "muse", "muse_code": return .muse
        default: return UsageProviderKind(rawValue: raw.lowercased())
        }
    }

    private static func intValue(_ value: Any?) -> Int {
        if let i = value as? Int { return i }
        if let u = value as? UInt64 { return Int(clamping: u) }
        if let n = value as? NSNumber { return n.intValue }
        return 0
    }

    private static func doubleValue(_ value: Any?) -> Double {
        if let d = value as? Double { return d }
        if let n = value as? NSNumber { return n.doubleValue }
        return 0
    }

    private static func parseUsageTotals(_ agg: [String: Any]?, sessionCount: Int) -> UsageTotals {
        guard let agg else { return .zero }
        let total = intValue(agg["totalTokens"])
        let cost = doubleValue(agg["effectiveCostUsd"]) > 0 ? doubleValue(agg["effectiveCostUsd"]) : doubleValue(agg["estimatedCostUsd"])
        let cacheRead = intValue(agg["cacheReadTokens"])
        let uncached = intValue(agg["inputTokens"])
        let cacheWrite = intValue(agg["cacheWriteTokens"])
        let output = intValue(agg["outputTokens"])
        let reasoning = intValue(agg["reasoningTokens"])
        let events = intValue(agg["eventCount"])
        let unpriced = intValue(agg["unpricedEventCount"])
        let unpricedShare = events > 0 ? Double(unpriced) / Double(events) : 0
        return UsageTotals(
            totalTokens: total,
            costUsd: cost,
            sessions: sessionCount,
            cachedInputTokens: cacheRead,
            uncachedInputTokens: uncached,
            cacheCreationTokens: cacheWrite,
            outputTokens: output,
            reasoningTokens: reasoning,
            cacheSavingsUsd: 0,
            unpricedShare: unpricedShare,
            records: events
        )
    }

    private static func parseUsageProviders(_ rows: [[String: Any]]?) -> [UsageProviderAmount] {
        (rows ?? []).compactMap { row in
            guard let provider = mapProvider(row["provider"] as? String),
                  let agg = row["aggregate"] as? [String: Any] else { return nil }
            let cost = doubleValue(agg["effectiveCostUsd"]) > 0 ? doubleValue(agg["effectiveCostUsd"]) : doubleValue(agg["estimatedCostUsd"])
            return UsageProviderAmount(
                provider: provider,
                totalTokens: intValue(agg["totalTokens"]),
                costUsd: cost
            )
        }
    }

    private static func parseUsageModels(_ rows: [[String: Any]]?) -> [UsageModelRow] {
        (rows ?? []).compactMap { row in
            guard let provider = mapProvider(row["provider"] as? String),
                  let model = row["model"] as? String, !model.isEmpty,
                  let agg = row["aggregate"] as? [String: Any] else { return nil }
            let cost = doubleValue(agg["effectiveCostUsd"]) > 0 ? doubleValue(agg["effectiveCostUsd"]) : doubleValue(agg["estimatedCostUsd"])
            return UsageModelRow(
                id: "\(provider.rawValue):\(model)",
                provider: provider,
                model: model,
                totalTokens: intValue(agg["totalTokens"]),
                costUsd: cost
            )
        }
    }

    private static func parseUsageDaily(_ rows: [[String: Any]]?, window: UsageWindow) -> [UsageBucket] {
        var grouped: [String: (tokens: Int, cost: Double, sessions: Int, byProvider: [UsageProviderAmount])] = [:]
        for row in rows ?? [] {
            guard let day = row["day"] as? String,
                  day >= window.sinceDay, day <= window.untilDay,
                  let agg = row["aggregate"] as? [String: Any] else { continue }
            let tokens = intValue(agg["totalTokens"])
            let cost = doubleValue(agg["effectiveCostUsd"]) > 0 ? doubleValue(agg["effectiveCostUsd"]) : doubleValue(agg["estimatedCostUsd"])
            let sessions = intValue(row["sessionCount"])
            var cur = grouped[day] ?? (0, 0, 0, [])
            cur.tokens += tokens
            cur.cost += cost
            cur.sessions += sessions
            if let provider = mapProvider(row["provider"] as? String) {
                cur.byProvider.append(UsageProviderAmount(provider: provider, totalTokens: tokens, costUsd: cost))
            }
            grouped[day] = cur
        }
        return grouped.keys.sorted().map { day in
            let v = grouped[day]!
            return UsageBucket(key: day, totalTokens: v.tokens, costUsd: v.cost, sessions: v.sessions, byProvider: v.byProvider)
        }
    }

    private static func parseUsageHourly(_ rows: [[String: Any]]?) -> [UsageBucket] {
        var grouped: [String: (tokens: Int, cost: Double, sessions: Int, byProvider: [UsageProviderAmount])] = [:]
        for row in rows ?? [] {
            guard let hour = row["hour"] as? String,
                  let agg = row["aggregate"] as? [String: Any] else { continue }
            let key = hour.contains(":") ? hour : "\(hour):00:00.000Z"
            let tokens = intValue(agg["totalTokens"])
            let cost = doubleValue(agg["effectiveCostUsd"]) > 0 ? doubleValue(agg["effectiveCostUsd"]) : doubleValue(agg["estimatedCostUsd"])
            let sessions = intValue(row["sessionCount"])
            var cur = grouped[key] ?? (0, 0, 0, [])
            cur.tokens += tokens
            cur.cost += cost
            cur.sessions += sessions
            if let provider = mapProvider(row["provider"] as? String) {
                cur.byProvider.append(UsageProviderAmount(provider: provider, totalTokens: tokens, costUsd: cost))
            }
            grouped[key] = cur
        }
        return grouped.keys.sorted().map { key in
            let v = grouped[key]!
            return UsageBucket(key: key, totalTokens: v.tokens, costUsd: v.cost, sessions: v.sessions, byProvider: v.byProvider)
        }
    }
}
