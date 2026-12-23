import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Which AI gets Google data and what the person has to agree to, as the shared core reads a computer's answer
/// (crates/goat2-client-core/src/domains/connectors/google.rs). A plan the computer cannot prove gets the careful question.
struct ConnectAppsGoogleRules: Equatable {
    /// Nil when the computer sends nothing.
    var computer: SettingsGoogleAITransfer?
    var perBot: [String: SettingsGoogleAITransfer] = [:]
    /// For a bot that is not in perBot. Stricter than the computer's rule when the bots' rules cannot be read.
    var unlistedBot: SettingsGoogleAITransfer?
    var perProvider: [String: SettingsGoogleAITransfer] = [:]

    private static let keys = ["googleAiTransfer", "googleAiTransferPerBot", "googleAiTransferPerProvider"]

    init(snapshot: [String: Any]) {
        let sent = snapshot.filter { Self.keys.contains($0.key) && !($0.value is NSNull) }
        guard !sent.isEmpty, let rules = Self.project(sent) else { return }
        let unlisted = Self.transfer(rules["googleAiTransferUnlistedBot"])
        computer = sent["googleAiTransfer"] is [String: Any] ? Self.transfer(rules["googleAiTransfer"]) : nil
        perBot = Self.transfers(rules["googleAiTransferPerBot"])
        unlistedBot = sent["googleAiTransferPerBot"] == nil ? nil : unlisted
        perProvider = Self.transfers(rules["googleAiTransferPerProvider"])
    }

    private static func project(_ sent: [String: Any]) -> [String: Any]? {
        #if canImport(GoatClientCore)
        let snapshot = LiveGoatCoreClientProjections.encodeJSON(sent.merging(["machineId": "computer"]) { $1 })
        let answer = GoatClientCore.projectConnectAppsJson(snapshotJson: snapshot, queryJson: "")
        return LiveGoatCoreClientProjections.parseJSONObject(answer)?["data"] as? [String: Any]
        #else
        return ConnectAppsGoogleRulesStandIn.project(sent)
        #endif
    }

    private static func transfers(_ value: Any?) -> [String: SettingsGoogleAITransfer] { (value as? [String: Any] ?? [:]).compactMapValues(transfer) }

    private static func transfer(_ value: Any?) -> SettingsGoogleAITransfer? {
        guard let rule = value as? [String: Any] else { return nil }
        let named = rule["fingerprint"] as? [String: Any]
        return SettingsGoogleAITransfer(
            policy: (rule["policy"] as? String).flatMap(SettingsGoogleAITransfer.Policy.init(rawValue:)) ?? .personalPlan,
            reason: rule["reason"] as? String, providerID: named?["providerId"] as? String, providerInstanceID: rule["providerInstanceId"] as? String,
            accountID: named?["accountId"] as? String, planTier: named?["planTier"] as? String, fingerprint: named?["hostFingerprint"] as? String,
            canAttestPaidKey: rule["canAttestPaidGeminiKey"] as? Bool == true, paidKeyAttested: rule["paidGeminiKeyAttested"] as? Bool == true
        )
    }
}

#if !canImport(GoatClientCore)
/// Answers for builds without the shared core, such as swift test on a Mac. ConnectAppsCoreRulesTests holds it to the core's own fixture.
enum ConnectAppsGoogleRulesStandIn {
    static func project(_ sent: [String: Any]) -> [String: Any] {
        let computer = rule(sent["googleAiTransfer"], fallback: "personal_plan_confirm")
        let fallback = computer["policy"] as? String == "free_gemini_blocked" ? "free_gemini_blocked" : "personal_plan_confirm"
        func rules(_ key: String) -> [String: Any] { (sent[key] as? [String: Any] ?? [:]).mapValues { rule($0, fallback: fallback) } }
        func unlisted(_ key: String) -> [String: Any] { sent[key].map { $0 is [String: Any] } ?? true ? computer : rule(nil, fallback: fallback) }
        return [
            "googleAiTransfer": computer, "googleAiTransferPerBot": rules("googleAiTransferPerBot"),
            "googleAiTransferUnlistedBot": unlisted("googleAiTransferPerBot"), "googleAiTransferPerProvider": rules("googleAiTransferPerProvider"),
        ]
    }

    private static func rule(_ value: Any?, fallback: String) -> [String: Any] {
        let sent = value as? [String: Any] ?? [:]
        func text(_ key: String) -> Any { LiveGoatCoreClientBotSettingsStore.nonEmpty(sent[key]) ?? NSNull() }
        let policy = text("policy") as? String ?? "", hasPlan = text("providerId") is String && text("planTier") is String
        let isKnown = ["free_gemini_blocked", "personal_plan_confirm"].contains(policy)
            || hasPlan && ["commercial_or_api_confirm", "local_only"].contains(policy)
        let fingerprint: [String: Any] = [
            "hostFingerprint": text("fingerprint"), "providerId": text("providerId"), "accountId": text("accountId"), "planTier": text("planTier"),
        ]
        return [
            "policy": isKnown ? policy : policy.hasSuffix("_blocked") ? "free_gemini_blocked" : fallback,
            "fingerprint": hasPlan || text("fingerprint") is String ? fingerprint : NSNull(),
            "providerInstanceId": text("providerInstanceId"), "reason": text("reason"),
            "canAttestPaidGeminiKey": policy == "free_gemini_blocked" && sent["canAttestPaidGeminiKey"] as? Bool == true,
            "paidGeminiKeyAttested": sent["paidGeminiKeyAttested"] as? Bool == true,
        ]
    }
}
#endif
