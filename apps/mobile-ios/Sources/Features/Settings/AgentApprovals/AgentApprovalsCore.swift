import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Shared projection & sanitization bridge matching `crates/goat2-client-core/src/domains/agent_approvals`.
/// Routes directly through Rust (`GoatClientCore`) when linked; fails closed on Rust errors.
public enum AgentApprovalsCore {
    public static func compactTimeLeft(_ remainingMs: Int64) -> String {
        let seconds = remainingMs <= 0 ? 0 : (remainingMs + 999) / 1000
        let hours = seconds / 3600
        let minutes = (seconds % 3600) / 60
        if hours > 0 { return "\(hours)h \(minutes)m" }
        if minutes > 0 { return "\(minutes)m \(seconds % 60)s" }
        return "\(seconds)s"
    }

    public static func formatLeaseTTL(_ seconds: Int64) -> String {
        HumanApprovalProjection.formatLeaseTTL(seconds)
    }

    public static func extractSafeOrigin(_ raw: String?) -> String? {
        HumanApprovalProjection.extractSafeOrigin(raw)
    }

    public static func sanitizeDisplayValue(_ raw: String) -> String {
        HumanApprovalProjection.sanitizeDisplayValue(raw)
    }

    public static func sanitizeUnverifiedReason(_ raw: String?) -> String? {
        HumanApprovalProjection.sanitizeUnverifiedReason(raw)
    }

    public static func sanitizeDisplayFields(_ fields: [SignedDisplayField]) -> [SignedDisplayField] {
        HumanApprovalProjection.sanitizeDisplayFields(fields)
    }

    public static func projectFromState(
        waitingCount: Int,
        activeLeases: [ScopedTaskLeaseView],
        standing: [StandingPermissionView],
        receipts: [ApprovalReceiptView],
        nowMs: Int64,
        remoteMachineID: String?,
        supportsLeaseRevoke: Bool,
        supportsReceiptUndo: Bool
    ) -> AgentApprovalsProjection {
        #if canImport(GoatClientCore)
        if let projected = projectViaRust(
            waitingCount: waitingCount,
            activeLeases: activeLeases,
            standing: standing,
            receipts: receipts,
            nowMs: nowMs,
            remoteMachineID: remoteMachineID,
            supportsLeaseRevoke: supportsLeaseRevoke,
            supportsReceiptUndo: supportsReceiptUndo
        ) {
            return projected
        }
        // Fail closed when Rust projection returns an error: never expose unredacted lease/receipt prose.
        let safeLeases = activeLeases.map {
            ScopedTaskLeaseView(
                leaseId: $0.leaseId,
                planHash: $0.planHash,
                targetNodes: $0.targetNodes,
                riskClass: $0.riskClass,
                expiresAtMs: $0.expiresAtMs,
                signedDisplayFields: [],
                unverifiedAgentReason: nil
            )
        }
        let safeReceipts = receipts.map {
            ApprovalReceiptView(
                receiptId: $0.receiptId,
                targetNode: $0.targetNode,
                decidedAtMs: $0.decidedAtMs,
                status: $0.status,
                signedDisplayFields: [],
                unverifiedAgentReason: nil,
                undo: $0.undo
            )
        }
        return projectFallback(
            waitingCount: waitingCount,
            activeLeases: safeLeases,
            standing: standing,
            receipts: safeReceipts,
            nowMs: nowMs,
            remoteMachineID: remoteMachineID,
            supportsLeaseRevoke: supportsLeaseRevoke,
            supportsReceiptUndo: supportsReceiptUndo
        )
        #else
        return projectFallback(
            waitingCount: waitingCount,
            activeLeases: activeLeases,
            standing: standing,
            receipts: receipts,
            nowMs: nowMs,
            remoteMachineID: remoteMachineID,
            supportsLeaseRevoke: supportsLeaseRevoke,
            supportsReceiptUndo: supportsReceiptUndo
        )
        #endif
    }

    public static func projectHumanApprovalCard(wireObject: [String: Any]) -> HumanApprovalCardView? {
        guard let data = try? JSONSerialization.data(withJSONObject: wireObject),
              let raw = String(data: data, encoding: .utf8) else {
            return nil
        }
        return projectHumanApprovalCard(wireJSON: raw)
    }

    public static func projectHumanApprovalCard(wireJSON: String) -> HumanApprovalCardView? {
        #if canImport(GoatClientCore)
        let envelope = GoatClientCore.projectHumanApprovalCardJson(wireJson: wireJSON)
        // Treat Rust's answer as authoritative: ok+null means no card; ok=false fails closed.
        return decodeHumanApprovalEnvelope(envelope)
        #else
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(wireJSON) else { return nil }
        return HumanApprovalProjection.projectFallback(root)
        #endif
    }

    #if canImport(GoatClientCore)
    private static func projectViaRust(
        waitingCount: Int,
        activeLeases: [ScopedTaskLeaseView],
        standing: [StandingPermissionView],
        receipts: [ApprovalReceiptView],
        nowMs: Int64,
        remoteMachineID: String?,
        supportsLeaseRevoke: Bool,
        supportsReceiptUndo: Bool
    ) -> AgentApprovalsProjection? {
        let standingGrants: [[String: Any]] = standing.compactMap { row in
            guard row.revokeKind == .standingGrant else { return nil }
            var obj: [String: Any] = [
                "grantId": row.grantId,
                "connectorId": row.app,
                "accountId": row.account,
                "action": row.action,
            ]
            if let target = row.target { obj["recipientOrTarget"] = target }
            if let createdAtMs = row.createdAtMs { obj["createdAtMs"] = createdAtMs }
            return obj
        }
        let botAllows: [[String: Any]] = standing.compactMap { row in
            guard row.revokeKind == .botReadOnlyAllow, let allow = row.revokeBotAllow else { return nil }
            return [
                "botId": allow.botId,
                "connectorId": allow.connectorId,
                "accountId": allow.accountId,
                "toolName": allow.toolName,
            ]
        }
        let connectors: [[String: Any]] = standing.compactMap { row in
            guard let allow = row.revokeBotAllow else { return nil }
            return ["id": allow.connectorId, "displayName": row.app]
        }
        let bots: [[String: Any]] = standing.compactMap { row in
            guard let allow = row.revokeBotAllow, let botName = row.bot else { return nil }
            return ["id": allow.botId, "name": botName]
        }
        let encoder = JSONEncoder()
        let leasesObj = (try? encoder.encode(activeLeases)).flatMap { try? JSONSerialization.jsonObject(with: $0) } ?? [Any]()
        let receiptsObj = (try? encoder.encode(receipts)).flatMap { try? JSONSerialization.jsonObject(with: $0) } ?? [Any]()
        var payload: [String: Any] = [
            "nowMs": nowMs,
            "waitingCount": waitingCount,
            "supportsLeaseRevoke": supportsLeaseRevoke,
            "supportsReceiptUndo": supportsReceiptUndo,
            "activeLeases": leasesObj,
            "receipts": receiptsObj,
            "bots": bots,
            "connectorsSnapshot": [
                "connectors": connectors,
                "standingGrants": standingGrants,
                "botReadOnlyAllows": botAllows,
            ],
        ]
        if let remoteMachineID { payload["remoteMachineId"] = remoteMachineID }
        guard let data = try? JSONSerialization.data(withJSONObject: payload),
              let inputJSON = String(data: data, encoding: .utf8) else {
            return nil
        }
        let envelope = GoatClientCore.projectAgentApprovalsJson(inputJson: inputJSON)
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(envelope),
              root["ok"] as? Bool == true,
              let outData = root["data"] as? [String: Any],
              let jsonData = try? JSONSerialization.data(withJSONObject: outData) else {
            return nil
        }
        return try? JSONDecoder().decode(AgentApprovalsProjection.self, from: jsonData)
    }

    private static func decodeHumanApprovalEnvelope(_ envelope: String) -> HumanApprovalCardView? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(envelope),
              root["ok"] as? Bool == true,
              let data = root["data"] as? [String: Any],
              let jsonData = try? JSONSerialization.data(withJSONObject: data) else {
            return nil
        }
        return try? JSONDecoder().decode(HumanApprovalCardView.self, from: jsonData)
    }
    #endif

    private static func projectFallback(
        waitingCount: Int,
        activeLeases: [ScopedTaskLeaseView],
        standing: [StandingPermissionView],
        receipts: [ApprovalReceiptView],
        nowMs: Int64,
        remoteMachineID: String?,
        supportsLeaseRevoke: Bool,
        supportsReceiptUndo: Bool
    ) -> AgentApprovalsProjection {
        let isRemote = !(remoteMachineID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        let effectiveWaiting = isRemote ? 0 : max(0, waitingCount)
        let projectedLeases = activeLeases.filter { $0.expiresAtMs > nowMs }.map { lease in
            let remaining = max(0, lease.expiresAtMs - nowMs)
            return ProjectedLease(
                leaseId: lease.leaseId,
                planHash: lease.planHash,
                targetNodes: lease.targetNodes,
                riskClass: lease.riskClass,
                riskTone: lease.riskClass.tone,
                expiresAtMs: lease.expiresAtMs,
                remainingMs: remaining,
                compactTimeLeft: compactTimeLeft(remaining),
                signedDisplayFields: sanitizeDisplayFields(lease.signedDisplayFields),
                unverifiedAgentReason: sanitizeUnverifiedReason(lease.unverifiedAgentReason),
                canRevoke: !isRemote && supportsLeaseRevoke
            )
        }
        let projectedStanding = standing.map { row in
            StandingPermissionView(
                grantId: row.grantId, app: row.app, account: row.account, action: row.action,
                target: row.target, bot: row.bot, createdAtMs: row.createdAtMs,
                revokeKind: row.revokeKind, revokeBotAllow: row.revokeBotAllow,
                canRevoke: !isRemote && row.canRevoke
            )
        }
        let projectedReceipts = receipts.map { receipt in
            ProjectedReceipt(
                receiptId: receipt.receiptId,
                targetNode: receipt.targetNode,
                decidedAtMs: receipt.decidedAtMs,
                status: receipt.status,
                statusTone: receipt.status.tone,
                signedDisplayFields: sanitizeDisplayFields(receipt.signedDisplayFields),
                unverifiedAgentReason: sanitizeUnverifiedReason(receipt.unverifiedAgentReason),
                undo: receipt.undo,
                canUndo: !isRemote && supportsReceiptUndo && receipt.status == .accepted && receipt.undo == .available
            )
        }.sorted { a, b in
            if a.decidedAtMs != b.decidedAtMs { return a.decidedAtMs > b.decidedAtMs }
            return a.receiptId < b.receiptId
        }
        return AgentApprovalsProjection(
            waitingCount: effectiveWaiting,
            activeLeases: projectedLeases,
            standing: projectedStanding,
            receipts: projectedReceipts,
            defaultReceiptsShown: AgentApprovalsProjection.defaultReceiptsShown,
            isEmptyActive: projectedLeases.isEmpty && projectedStanding.isEmpty,
            isRemoteReadOnly: isRemote
        )
    }
}
