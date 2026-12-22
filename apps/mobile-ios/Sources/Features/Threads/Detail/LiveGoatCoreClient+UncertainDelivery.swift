import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Request IDs of messages sent directly, once per attempt, because the outbox does not count those. Kept across launches, as
/// a message whose answer never came stays in the outbox across launches too.
final class LiveDirectSendLedger: @unchecked Sendable {
    static let shared = LiveDirectSendLedger()
    private static let key = "goat.outbox.directSends", limit = 64
    private let lock = NSLock()
    private let defaults: UserDefaults
    private var active: [String: Int] = [:]

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    func begin(_ requestID: String) {
        update { $0.append(requestID) }
        lock.withLock { active[requestID, default: 0] += 1 }
    }

    /// The attempt is over, whether or not its answer came.
    func end(_ requestID: String) {
        lock.withLock {
            let left = (active[requestID] ?? 0) - 1
            active[requestID] = left > 0 ? left : nil
        }
    }

    func isActive(_ requestID: String) -> Bool { lock.withLock { active[requestID] != nil } }

    func settle(_ requestID: String) {
        update { $0.removeAll { $0 == requestID } }
    }

    func attempts(_ requestID: String) -> Int {
        lock.withLock { stored.count { $0 == requestID } }
    }

    private var stored: [String] { defaults.stringArray(forKey: Self.key) ?? [] }

    private func update(_ change: (inout [String]) -> Void) {
        lock.withLock {
            var ids = stored
            change(&ids)
            defaults.set(Array(ids.suffix(Self.limit)), forKey: Self.key)
        }
    }
}

extension LiveGoatCoreClient {
    /// The connection dropped or the answer never came, so the host may have the message.
    static func mayHaveReachedHost(_ error: any Error) -> Bool {
        switch error as? GoatCoreError {
        case .environmentOffline: true
        case .rpcFailure(let message): message.contains("timed out after")
        default: false
        }
    }

    /// Keeps a message whose send was cut off in the outbox. It goes out again under the same request ID, which the host
    /// accepts only once.
    func keepCutOffMessage(
        entryID: String, environmentID: String, threadID: String, scopedThreadID: String, text: String, attachments: [ComposerAttachmentItem]
    ) -> ComposerDispatchResult {
        invalidateOutboxEmptyCache(for: environmentID)
        if lock.withLock({ socketIDByEnv[environmentID] != nil }) {
            LiveOutboxRetryTimers.shared.arm(client: self, environmentID: environmentID, afterMs: 300)
        }
        notifyPendingOutboxChanged(environmentID: environmentID, threadID: threadID, isNewThreadCreation: false)
        let entry = OutboxMessageEntry(
            id: entryID, threadID: scopedThreadID, text: text, attachments: attachments, waitReason: .deliveryUncertain, status: .queued
        )
        let message = ThreadMessageItem(
            id: entryID, role: .user, authorLabel: "You", body: text, timestampLabel: "", isStreaming: false,
            createdAt: entry.createdAt, localTime: .queued(entry)
        )
        return ComposerDispatchResult(message: message, runState: .idle)
    }

    /// Records that a waiting message is being sent directly, until the returned closure runs.
    func beginDirectSend(entryID: String) -> () -> Void {
        guard let record = try? persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: nil) else { return {} }
        LiveDirectSendLedger.shared.begin(record.clientRequestID)
        return { LiveDirectSendLedger.shared.end(record.clientRequestID) }
    }

    /// How often a waiting message was tried, or nil when it no longer waits.
    func outboxAttempts(entryID: String, environmentID: String) -> Int? {
        guard let record = try? persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: environmentID) else { return nil }
        let direct = LiveDirectSendLedger.shared.attempts(record.clientRequestID)
        #if canImport(GoatClientCore)
        if let entry = try? nativeComposerOutboxHandle?.listOutboxEntries(environmentId: record.environmentID, scopeId: nil)
            .first(where: { $0.entryId == entryID }) {
            return Int(entry.lifetimeAttempts) + direct
        }
        #endif
        return (record.status.lowercased() == "queued" && record.lastError == nil ? 0 : 1) + direct
    }

    /// Asks the host for the thread's log, back to the time the message was written. Throws when that gives no certain answer.
    func hostHasInput(threadID: String, machineID: String?, clientRequestID: String, writtenAtMs: UInt64) async throws -> Bool {
        if hostAcceptedInput(threadID: threadID, machineID: machineID, clientRequestID: clientRequestID) { return true }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        // The phone's clock and the host's may differ.
        let writtenAt = writtenAtMs > 0 ? Date(timeIntervalSince1970: Double(writtenAtMs) / 1000).addingTimeInterval(-600) : nil
        var before = UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        for _ in 0..<10 {
            let raw = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID, method: "read_page",
                paramsJSON: buildReadPageParamsJSON(target: target, before: before, limit: 500)
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
            guard let page = (root?["page"] as? [String: Any]) ?? root, let lines = page["lines"] as? [[String: Any]],
                  let hasMore = page["hasMore"] as? Bool else { break }
            if Self.accepts(clientRequestID, in: lines) { return true }
            guard hasMore else { return false }
            let oldest = lines.compactMap { line in LiveGoatCoreClientProjections.uint64Value(line["seq"]).map { ($0, line) } }
                .min { $0.0 < $1.0 }
            guard let oldest, oldest.0 < before else { break }
            if let writtenAt, let at = (oldest.1["at"] as? String).flatMap(LiveGoatCoreClientFrames.parseRFC3339Ms),
               Date(timeIntervalSince1970: Double(at) / 1000) < writtenAt { return false }
            before = oldest.0
        }
        throw GoatCoreError.rpcFailure(message: "The host could not confirm whether it has this message.")
    }

    func hostAcceptedInput(threadID: String, machineID: String?, clientRequestID: String) -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let lines = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.lines else { return false }
        return Self.accepts(clientRequestID, in: lines)
    }

    private static func accepts(_ clientRequestID: String, in lines: [[String: Any]]) -> Bool {
        !clientRequestID.isEmpty && lines.contains {
            ($0["type"] as? String) == "input.accepted" && ($0["clientRequestId"] as? String) == clientRequestID
        }
    }

    /// An edit goes out as a new message, so the host must not have the old one. Returns the attempts so far once that is certain.
    @discardableResult
    func confirmEditable(threadID: String, entryID: String, environmentID: String?) async throws -> Int {
        guard let record = try persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: environmentID),
              let attempts = outboxAttempts(entryID: entryID, environmentID: record.environmentID) else {
            throw GoatCoreError.rpcFailure(message: "That queued message is no longer pending.")
        }
        guard !isBeingSent(record) else { throw Self.beingSent }
        let arrived: Bool
        do {
            arrived = attempts == 0
                ? hostAcceptedInput(threadID: threadID, machineID: nil, clientRequestID: record.clientRequestID)
                : try await hostHasInput(
                    threadID: threadID, machineID: nil, clientRequestID: record.clientRequestID, writtenAtMs: record.createdAtMs
                )
        } catch {
            throw GoatCoreError.rpcFailure(message: GoatL10n.isKoreanLocale()
                ? "이 메시지는 이미 전송되었을 수 있습니다. 호스트에 연결된 뒤 다시 수정하세요."
                : "This message may already have been sent. Edit it again once the host is connected.")
        }
        if arrived { throw GoatCoreError.rpcFailure(message: "That message was already sent.") }
        try requireUntouched(entryID: entryID, environmentID: record.environmentID, attempts: attempts)
        return attempts
    }

    /// Removes a message that goes back to the composer, unless it was tried again since it was confirmed.
    func takeBackForEdit(entryID: String, environmentID: String?, attempts: Int) async throws {
        try requireUntouched(entryID: entryID, environmentID: environmentID, attempts: attempts)
        try await cancelOutboxMessage(entryID: entryID)
    }

    private func requireUntouched(entryID: String, environmentID: String?, attempts: Int) throws {
        guard let record = try persistedOutboxRecord(entryID: entryID, preferredEnvironmentID: environmentID), !isBeingSent(record),
              outboxAttempts(entryID: entryID, environmentID: record.environmentID) == attempts else { throw Self.beingSent }
    }

    private func isBeingSent(_ record: NativeOutboxEntryRecord) -> Bool {
        ["sending", "in_flight"].contains(record.status.lowercased()) || LiveDirectSendLedger.shared.isActive(record.clientRequestID)
    }

    static var beingSent: GoatCoreError {
        .rpcFailure(message: GoatL10n.isKoreanLocale() ? "이 메시지를 지금 보내는 중입니다." : "This message is being sent right now.")
    }
}

@MainActor
extension ThreadDetailViewModel {
    /// Moves a message whose send was cut off from the feed to the queue.
    func showKeptMessage(_ entry: OutboxMessageEntry, replacing optimisticID: String? = nil) {
        silentRefreshGeneration &+= 1
        if let optimisticID {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
        }
        if !outboxEntries.contains(where: { $0.id == entry.id }) {
            locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
            outboxEntries.append(entry)
        }
        sendErrorMessage = GoatL10n.isKoreanLocale()
            ? "호스트의 응답이 없습니다. 연결되면 메시지를 다시 보냅니다."
            : "The host did not answer. The message is sent again once it is connected."
    }

    private static let waitingPlans = ThreadDetailSideStates { WaitingPlanAnswers() }

    /// The plan's answer waits in the outbox. The plan counts as answered while it does, so nobody answers it twice.
    func holdPlanAnswer(_ message: ThreadMessageItem, planID: String) {
        guard case .queued(let kept) = message.localTime else { return }
        showKeptMessage(kept)
        Self.waitingPlans.state(for: self).planIDByEntryID[kept.id] = planID
    }

    /// The waiting answer left the outbox unsent, so the plan can be answered again.
    func reopenPlan(answeredBy entryID: String) {
        guard let planID = Self.waitingPlans.state(for: self).planIDByEntryID.removeValue(forKey: entryID) else { return }
        settledProposedPlanStatusByID[planID] = nil
        patchProposedPlanStatus(planID: planID, status: .pending)
        syncActionableProposedPlanBridge()
    }
}

/// Outbox entries that carry the answer to a proposed plan.
@MainActor
final class WaitingPlanAnswers {
    var planIDByEntryID: [String: String] = [:]
}
