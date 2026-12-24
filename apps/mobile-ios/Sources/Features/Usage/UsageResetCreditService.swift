import Foundation

extension LiveGoatCoreClient {
    /// Exact wire RPC method for provider reset credit redemption
    /// (`packages/contracts/src/rpc.ts:575`, Android `LiveCloudAndNewTaskCalls.kt:444`).
    public static let providerConsumeResetCreditMethod = "provider.consumeResetCredit"

    /// Capability a host lists in \`phone_hello\` once it handles \`providerConsumeResetCreditMethod\`. No GOAT 2 host does yet.
    public static let resetCreditCapability = "provider.consumeResetCredit"

    func supportsResetCredits(environmentID: String) -> Bool {
        frames.livePreview.hasCapability(Self.resetCreditCapability, for: environmentID)
    }

    /// Redeems a provider usage rate-limit reset credit over the live Pen WebSocket.
    public func consumeUsageResetCredit(
        environmentID: String?,
        accountID: String,
        creditID: String? = nil
    ) async throws -> UsageResetCreditResult {
        let cleanAccount = accountID.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanCredit = creditID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        guard !cleanAccount.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Provider account is required to redeem a reset credit.")
        }

        let sourceTarget = Self.parseUsageLimitSourceTarget(cleanAccount)
        if sourceTarget != nil && cleanCredit == nil {
            throw GoatCoreError.rpcFailure(message: "A reset credit identifier is required for this account.")
        }

        let resolvedEnvID: String
        if let explicit = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            resolvedEnvID = explicit
        } else {
            resolvedEnvID = try resolveEnvironmentID(explicit: nil)
        }

        guard supportsResetCredits(environmentID: resolvedEnvID) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
                ? "초기화 크레딧을 사용하려면 데스크톱의 GOAT가 더 새로운 버전이어야 해요."
                : "Using a reset credit needs a newer version of GOAT on your desktop.")
        }

        var params: [String: Any] = [:]
        if let sourceTarget, let cleanCredit {
            params["sourceId"] = sourceTarget.sourceID
            params["accountId"] = sourceTarget.accountID
            params["creditId"] = cleanCredit
        } else {
            params["instanceId"] = cleanAccount
            if let cleanCredit {
                params["creditId"] = cleanCredit
            }
        }

        let raw: String?
        do {
            raw = try await performCanonicalRPCWithStructuredError(
                environmentID: resolvedEnvID,
                method: Self.providerConsumeResetCreditMethod,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        } catch {
            if let structured = error as? LiveStructuredRPCError {
                let msg = structured.message.trimmingCharacters(in: .whitespacesAndNewlines)
                throw GoatCoreError.rpcFailure(message: msg.isEmpty ? "Could not use the reset credit." : msg)
            }
            throw error
        }

        let parsed = try Self.parseConsumeResetCreditResult(rawJSON: raw)
        if parsed.outcome == .reset {
            lock.withLock {
                _ = cachedUsageLedgerByEnv.removeValue(forKey: resolvedEnvID)
            }
        }
        return parsed
    }

    static func parseUsageLimitSourceTarget(_ accountID: String) -> (sourceID: String, accountID: String)? {
        let prefixes = ["source:", "hub:"]
        guard let prefix = prefixes.first(where: { accountID.hasPrefix($0) }) else { return nil }
        let rest = String(accountID.dropFirst(prefix.count))
        guard let sep = rest.firstIndex(of: ":"), sep > rest.startIndex, sep < rest.index(before: rest.endIndex) else {
            return nil
        }
        let sourceID = String(rest[..<sep]).trimmingCharacters(in: .whitespacesAndNewlines)
        let rawAccountID = String(rest[rest.index(after: sep)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sourceID.isEmpty, !rawAccountID.isEmpty else { return nil }
        return (sourceID, rawAccountID)
    }

    static func parseConsumeResetCreditResult(rawJSON: String?) throws -> UsageResetCreditResult {
        guard let rawJSON,
              let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            throw GoatCoreError.rpcFailure(message: "Invalid reset credit response from host.")
        }
        let payload = (root["value"] as? [String: Any])
            ?? (root["result"] as? [String: Any])
            ?? root
        let rawOutcome = (payload["outcome"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let outcome: UsageResetCreditOutcome
        switch rawOutcome {
        case "reset":
            outcome = .reset
        case "nothingToReset", "nothing_to_reset":
            outcome = .nothingToReset
        case "noCredit", "no_credit":
            outcome = .noCredit
        case "alreadyRedeemed", "already_redeemed":
            outcome = .alreadyRedeemed
        default:
            throw GoatCoreError.rpcFailure(message: "Host did not confirm reset credit redemption.")
        }
        let warning = (payload["warning"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
        return UsageResetCreditResult(outcome: outcome, warning: warning)
    }

    /// Parses full `resetCredits` wire payload (matching Android `LiveGoatCoreClientUsageAndCatalog.kt:540-585`).
    static func parseResetCreditsWire(
        _ obj: [String: Any]?,
        environmentID: String?,
        providerInstanceID: String?,
        canManage: Bool = true
    ) -> UsageResetCredits? {
        guard let obj else { return nil }
        let rawCount: Int? = (obj["availableCount"] as? Int)
            ?? (obj["availableCount"] as? NSNumber).map(\.intValue)
        guard let count = rawCount, count >= 0 else { return nil }
        let nextExpiresAt = RFC3339FastParser.parseDate(obj["nextExpiresAt"] as? String)
        let expiresIn = (obj["expiresIn"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? nextExpiresAt.map { UsageFormatting.formatDuration(max(0, $0.timeIntervalSinceNow * 1000)) }
        let nextCreditID = (obj["nextCreditId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let rawOptions = obj["options"] as? [[String: Any]] ?? []
        var options: [UsageResetCreditOption] = []
        for item in rawOptions {
            guard let cid = (item["creditId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !cid.isEmpty,
                  let label = (item["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty else {
                continue
            }
            let optCount = max(0, (item["availableCount"] as? Int) ?? (item["availableCount"] as? NSNumber)?.intValue ?? 0)
            let optExpires = RFC3339FastParser.parseDate(item["expiresAt"] as? String)
            let optDesc = (item["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? "Redeeming a reset credit clears your current rate-limit window."
            options.append(UsageResetCreditOption(
                creditID: cid,
                label: label,
                availableCount: optCount,
                expiresAt: optExpires,
                confirmDescription: optDesc
            ))
        }
        if options.isEmpty, let nextCreditID, count > 0 {
            options.append(UsageResetCreditOption(
                creditID: nextCreditID,
                label: "Reset window",
                availableCount: count,
                expiresAt: nextExpiresAt,
                confirmDescription: "Redeeming a reset credit clears your current rate-limit window."
            ))
        }
        let wireManage = (obj["canManage"] as? Bool) ?? canManage
        return UsageResetCredits(
            availableCount: count,
            expiresIn: expiresIn,
            canManage: wireManage,
            nextCreditID: nextCreditID ?? options.first?.creditID,
            nextExpiresAt: nextExpiresAt,
            options: options,
            environmentID: environmentID,
            providerInstanceID: providerInstanceID
        )
    }

    /// Hydrates environment/manageability context onto limits merged from `LiveProviderAccountsStore`
    /// so a connected host that advertises \`resetCreditCapability\` can redeem banked reset credits. Any other host shows the
    /// balance only, whatever its limits payload says.
    static func hydrateResetCreditContext(
        _ limits: [UsageLimitAccount],
        environmentID: String,
        connected: Bool,
        supportsResetCredits: Bool = false
    ) -> [UsageLimitAccount] {
        limits.map { account in
            guard var credits = account.resetCredits else { return account }
            var updated = account
            if credits.environmentID == nil || credits.environmentID?.isEmpty == true {
                credits.environmentID = environmentID
            }
            if credits.providerInstanceID == nil || credits.providerInstanceID?.isEmpty == true {
                credits.providerInstanceID = account.id
            }
            credits.canManage = connected && supportsResetCredits && (credits.canManage || credits.availableCount > 0)
            updated.resetCredits = credits
            return updated
        }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
