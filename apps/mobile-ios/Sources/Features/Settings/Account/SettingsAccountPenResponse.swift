import Foundation

/// Decodes account responses without treating a deletion timeout as a completed deletion.
enum SettingsAccountPenResponse {
    static func status(_ raw: [String: Any]) throws -> SettingsAccountStatus {
        let pending = raw["deletionPending"] as? Bool == true || raw["status"] as? String == "deleting"
        let accountRaw = raw["account"] as? [String: Any]
        var identity: SettingsAccountIdentity?
        if !pending, let accountRaw, let id = TextValue.nonEmpty(accountRaw["accountId"]) {
            let email = TextValue.nonEmpty(accountRaw["email"])
            identity = SettingsAccountIdentity(accountID: id, email: email,
                displayName: TextValue.nonEmpty(accountRaw["displayName"]) ?? email ?? "",
                provider: TextValue.nonEmpty(accountRaw["provider"]) ?? "google")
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
            ? (TextValue.nonEmpty(raw["deletionError"]) ?? TextValue.nonEmpty(raw["lastDeleteError"]))
                .map { sanitizeCloudAccountError($0) }
            : nil
        return SettingsAccountStatus(authenticated: authenticated, account: identity,
            earlyAccessTier: authenticated ? TextValue.nonEmpty(earlyAccess?["tier"]) : nil,
            meshBound: raw["meshBound"] as? Bool == true, deletionPending: pending,
            pendingDeletionEmail: pending ? TextValue.nonEmpty(raw["pendingDeletionEmail"]) : nil,
            pendingDeletionAccountID: pending ? TextValue.nonEmpty(raw["pendingDeletionAccountId"]) : nil,
            deletionHold: raw["deletionHold"] as? Bool == true,
            activeRunsCount: raw["activeRunsCount"] as? Int,
            pendingDeletionSteps: deletionSteps,
            pendingDeletionInFlight: inFlightDeletion,
            pendingDeletionError: deletionError,
            billingPlanName: authenticated ? (TextValue.nonEmpty(plan?["name"]) ?? TextValue.nonEmpty(billing?["planName"])) : nil,
            billingStatus: authenticated ? (TextValue.nonEmpty(billing?["status"]) ?? TextValue.nonEmpty(earlyAccess?["status"])) : nil)
    }

    static func delete(statusCode: Int, body: [String: Any]) throws -> SettingsAccountDeleteOutcome {
        let inFlight = body["inFlight"] as? Bool == true || statusCode == 504 || body["error"] as? String == "account_deletion_in_progress"
        let nested = body["status"] as? [String: Any]
        return SettingsAccountDeleteOutcome(deleted: (200..<300).contains(statusCode) && body["deleted"] as? Bool == true,
            inFlight: inFlight, message: TextValue.nonEmpty(body["message"]).map { sanitizeCloudAccountError($0) }, steps: steps(body["steps"]), partialWarnings: steps(body["partialWarnings"]),
            status: try nested.map { try status($0) })
    }

    private static func steps(_ value: Any?) -> [SettingsAccountStep] {
        (value as? [[String: Any]] ?? []).compactMap { item in
            guard let step = TextValue.nonEmpty(item["step"]), let state = TextValue.nonEmpty(item["status"]) else { return nil }
            return SettingsAccountStep(step: step, status: state, detail: TextValue.nonEmpty(item["detail"]).map { sanitizeCloudAccountError($0) })
        }
    }
}
