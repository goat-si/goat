import Foundation

/// Decodes account responses without treating a deletion timeout as a completed deletion.
enum SettingsAccountPenResponse {
    static func status(_ raw: [String: Any]) throws -> SettingsAccountStatus {
        let pending = raw["deletionPending"] as? Bool == true || raw["status"] as? String == "deleting"
        let accountRaw = raw["account"] as? [String: Any]
        var identity: SettingsAccountIdentity?
        if !pending, let accountRaw, let id = nonEmpty(accountRaw["accountId"]) {
            let email = nonEmpty(accountRaw["email"])
            identity = SettingsAccountIdentity(accountID: id, email: email,
                displayName: nonEmpty(accountRaw["displayName"]) ?? email ?? "",
                provider: nonEmpty(accountRaw["provider"]) ?? "google")
        }
        let authenticated = !pending && raw["authenticated"] as? Bool == true && identity != nil
        let earlyAccess = raw["earlyAccess"] as? [String: Any]
        let billing = raw["billing"] as? [String: Any]
        let plan = (raw["plan"] as? [String: Any]) ?? (billing?["plan"] as? [String: Any])
        let inFlightDeletion = raw["inFlightDeletion"] as? Bool == true
            || raw["inFlight"] as? Bool == true
            || raw["status"] as? String == "deleting"
        let hasActiveDeletion = pending || inFlightDeletion
        let deletionSteps = hasActiveDeletion ? steps(raw["deletionSteps"] ?? raw["steps"]) : []
        let deletionError = hasActiveDeletion
            ? (nonEmpty(raw["deletionError"]) ?? nonEmpty(raw["lastDeleteError"]))
                .map { sanitizeCloudAccountError($0) }
            : nil
        return SettingsAccountStatus(authenticated: authenticated, account: identity,
            earlyAccessTier: authenticated ? nonEmpty(earlyAccess?["tier"]) : nil,
            meshBound: raw["meshBound"] as? Bool == true, deletionPending: pending,
            pendingDeletionEmail: pending ? nonEmpty(raw["pendingDeletionEmail"]) : nil,
            pendingDeletionAccountID: pending ? nonEmpty(raw["pendingDeletionAccountId"]) : nil,
            deletionHold: raw["deletionHold"] as? Bool == true,
            activeRunsCount: raw["activeRunsCount"] as? Int,
            pendingDeletionSteps: deletionSteps,
            pendingDeletionInFlight: inFlightDeletion,
            pendingDeletionError: deletionError,
            billingPlanName: authenticated ? (nonEmpty(plan?["name"]) ?? nonEmpty(billing?["planName"])) : nil,
            billingStatus: authenticated ? (nonEmpty(billing?["status"]) ?? nonEmpty(earlyAccess?["status"])) : nil)
    }

    static func delete(statusCode: Int, body: [String: Any]) throws -> SettingsAccountDeleteOutcome {
        let inFlight = body["inFlight"] as? Bool == true || statusCode == 504 || body["error"] as? String == "account_deletion_in_progress"
        let nested = body["status"] as? [String: Any]
        return SettingsAccountDeleteOutcome(deleted: (200..<300).contains(statusCode) && body["deleted"] as? Bool == true,
            inFlight: inFlight, message: nonEmpty(body["message"]).map { sanitizeCloudAccountError($0) }, steps: steps(body["steps"]), partialWarnings: steps(body["partialWarnings"]),
            status: try nested.map { try status($0) })
    }

    private static func nonEmpty(_ value: Any?) -> String? {
        guard let value = value as? String else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func steps(_ value: Any?) -> [SettingsAccountStep] {
        (value as? [[String: Any]] ?? []).compactMap { item in
            guard let step = nonEmpty(item["step"]), let state = nonEmpty(item["status"]) else { return nil }
            return SettingsAccountStep(step: step, status: state, detail: nonEmpty(item["detail"]).map { sanitizeCloudAccountError($0) })
        }
    }
}
