import Foundation
import Observation

/// Presentation ViewModel for GOAT 1-style Priority Inbox (`Needs You`, `Running`, `Unread Done`, `Snoozed`)
/// enforcing verified biometric authorization for protected approvals.
@Observable
@MainActor
public final class InboxViewModel {
    public var filterSelection: InboxFilterSelection = .allBuckets
    public var inlineAnswerDrafts: [String: String] = [:]
    public private(set) var inFlightItemIDs: Set<String> = []
    public private(set) var actionErrorMessage: String?

    public init() {}

    public func sections(from items: [InboxDecisionItem]) -> [InboxBucketSection] {
        let orderedBuckets: [InboxPriorityBucket]
        switch filterSelection {
        case .allBuckets:
            orderedBuckets = [.needsYou, .running, .unreadDone, .snoozed]
        case .bucket(let bucket):
            orderedBuckets = [bucket]
        }
        return orderedBuckets.compactMap { bucket in
            let matching = items.filter { $0.bucket == bucket }
            guard !matching.isEmpty else { return nil }
            return InboxBucketSection(bucket: bucket, items: matching)
        }
    }

    public func count(for bucket: InboxPriorityBucket, in items: [InboxDecisionItem]) -> Int {
        items.filter { $0.bucket == bucket }.count
    }

    public func unreadCount(in items: [InboxDecisionItem]) -> Int {
        items.filter(\.isUnread).count
    }

    public func draftAnswer(for itemID: String) -> String {
        inlineAnswerDrafts[itemID] ?? ""
    }

    public func setDraftAnswer(_ text: String, for itemID: String) {
        inlineAnswerDrafts[itemID] = text
    }

    /// Resolves an approval decision. When `item.requiresBiometricApproval` is true and `action == .approve`,
    /// requires verified biometric authorization before dispatching to `client.resolveDecision`.
    public func resolve(
        item: InboxDecisionItem,
        action: InboxDecisionAction,
        using client: any GoatCoreClientProtocol,
        authorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer()
    ) async -> Bool {
        await performItemAction(itemID: item.id) {
            if action == .approve && item.requiresBiometricApproval {
                let authOutcome = await authorizer.authorizeApproval(
                    reason: "Authenticate to approve: \(item.title)"
                )
                switch authOutcome {
                case .authorized:
                    break
                case .cancelled:
                    throw GoatCoreError.rpcFailure(message: "Biometric approval cancelled.")
                case .denied(let reason), .unavailable(let reason):
                    throw GoatCoreError.rpcFailure(message: reason)
                }
            }
            try await client.resolveDecision(decisionID: item.id, action: action)
        }
    }

    /// Resolves an unprotected decision by ID (fail-closed if caller requires biometric enforcement).
    public func resolve(
        itemID: String,
        action: InboxDecisionAction,
        requiresBiometricApproval: Bool = false,
        using client: any GoatCoreClientProtocol,
        authorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer()
    ) async -> Bool {
        let synthetic = InboxDecisionItem(
            id: itemID,
            threadID: "",
            kind: .approval,
            title: "Protected approval",
            summary: "",
            sourceLabel: "",
            ageLabel: "",
            requiresBiometricApproval: requiresBiometricApproval
        )
        return await resolve(item: synthetic, action: action, using: client, authorizer: authorizer)
    }

    public func submitAnswer(
        itemID: String,
        answer: String? = nil,
        using client: any GoatCoreClientProtocol
    ) async -> Bool {
        let resolved = (answer ?? inlineAnswerDrafts[itemID] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !resolved.isEmpty else {
            actionErrorMessage = "Enter or choose an answer before submitting."
            return false
        }
        let ok = await performItemAction(itemID: itemID) {
            try await client.answerDecision(decisionID: itemID, answer: resolved)
        }
        if ok {
            inlineAnswerDrafts.removeValue(forKey: itemID)
        }
        return ok
    }

    public func snooze(
        itemID: String,
        durationLabel: String = "1h",
        using client: any GoatCoreClientProtocol
    ) async -> Bool {
        await performItemAction(itemID: itemID) {
            try await client.snoozeInboxItem(itemID: itemID, durationLabel: durationLabel)
        }
    }

    public func unsnooze(
        itemID: String,
        using client: any GoatCoreClientProtocol
    ) async -> Bool {
        await performItemAction(itemID: itemID) {
            try await client.unsnoozeInboxItem(itemID: itemID)
        }
    }

    public func markRead(
        itemID: String,
        using client: any GoatCoreClientProtocol
    ) async -> Bool {
        await performItemAction(itemID: itemID) {
            try await client.markInboxItemRead(itemID: itemID)
        }
    }

    public func markAllRead(using client: any GoatCoreClientProtocol) async -> Bool {
        actionErrorMessage = nil
        do {
            try await client.markAllInboxRead()
            return true
        } catch {
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    private func performItemAction(itemID: String, operation: () async throws -> Void) async -> Bool {
        guard !inFlightItemIDs.contains(itemID) else { return false }
        inFlightItemIDs.insert(itemID)
        actionErrorMessage = nil
        defer { inFlightItemIDs.remove(itemID) }

        do {
            try await operation()
            return true
        } catch {
            actionErrorMessage = error.localizedDescription
            return false
        }
    }
}
