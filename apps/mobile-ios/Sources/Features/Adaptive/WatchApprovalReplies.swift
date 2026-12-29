// Watch approval token issuer, reply decode, outcomes, closed error, and reply handler.
// Port of origin/goat2:apps/mobile/src/features/watch/watchApprovalHook.ts
// and the approval-token reissue in origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivityRuntime.ts.

import Foundation

public struct WatchApprovalTokenIssuer: Sendable {
    public static let maxApprovals = 32

    private var issued: [String: LocalApprovalAction] = [:]
    private var byToken: [String: LocalApprovalAction] = [:]

    public init() {}

    public mutating func reissue(_ approvals: [LocalApprovalRef], newToken: () -> String) -> [LocalApprovalAction] {
        var next: [String: LocalApprovalAction] = [:]
        var ordered: [LocalApprovalAction] = []
        for ref in approvals.prefix(Self.maxApprovals) {
            // P0-2: Refuse blind, truncated, or biometric-required Watch approvals.
            guard WatchApprovalSecurityPolicy.isEligibleForToken(ref),
                  let shownText = ref.shownText?.trimmingCharacters(in: .whitespacesAndNewlines)
            else { continue }
            let key = ref.environmentID + "\u{0}" + ref.requestID
            if next[key] != nil {
                continue
            }
            let hash = WatchApprovalSecurityPolicy.shownTextHash(shownText)
            let action: LocalApprovalAction
            // Rotate token whenever thread OR canonical shown text changes.
            if let kept = issued[key], kept.threadID == ref.threadID, kept.shownTextHash == hash {
                action = kept
            } else {
                action = LocalApprovalAction(
                    environmentID: ref.environmentID,
                    threadID: ref.threadID,
                    requestID: ref.requestID,
                    actionToken: newToken(),
                    shownText: shownText,
                    shownTextHash: hash
                )
            }
            next[key] = action
            ordered.append(action)
        }
        issued = next
        byToken = Dictionary(ordered.map { ($0.actionToken, $0) }, uniquingKeysWith: { _, latest in latest })
        return ordered
    }

    public func action(matching reply: WatchApprovalReply) -> LocalApprovalRef? {
        guard let action = matchedAction(for: reply) else { return nil }
        return LocalApprovalRef(
            environmentID: action.environmentID,
            threadID: action.threadID,
            requestID: action.requestID,
            shownText: action.shownText,
            requiresBiometricApproval: false,
            isTruncated: false
        )
    }

    public func matchedAction(for reply: WatchApprovalReply) -> LocalApprovalAction? {
        guard let action = byToken[reply.actionToken],
              action.requestID == reply.approvalID,
              action.environmentID == reply.environmentID,
              action.threadID == reply.threadID
        else {
            return nil
        }
        if reply.decision == .approve {
            guard let hash = reply.shownTextHash, !hash.isEmpty, hash == action.shownTextHash else {
                return nil
            }
        }
        return action
    }
}

// MARK: - Watch approval replies

public enum WatchApprovalDecision: String, Codable, Hashable, Sendable {
    case approve
    case deny

    public var hostDecision: String {
        switch self {
        case .approve: return "accept"
        case .deny: return "decline"
        }
    }
}

public struct WatchApprovalReply: Equatable, Hashable, Sendable {
    public var v: Int = 1
    public var approvalID: String
    public var actionToken: String
    public var decision: WatchApprovalDecision
    public var environmentID: String
    public var threadID: String
    public var nonce: String
    public var issuedAtMs: Int64
    public var shownTextHash: String?

    public init(
        approvalID: String,
        actionToken: String,
        decision: WatchApprovalDecision,
        environmentID: String,
        threadID: String,
        nonce: String,
        issuedAtMs: Int64,
        shownTextHash: String? = nil,
        v: Int = 1
    ) {
        self.v = v
        self.approvalID = approvalID
        self.actionToken = actionToken
        self.decision = decision
        self.environmentID = environmentID
        self.threadID = threadID
        self.nonce = nonce
        self.issuedAtMs = issuedAtMs
        self.shownTextHash = shownTextHash
    }

    public static func decode(_ raw: Any?) -> WatchApprovalReply? {
        guard let raw, !(raw is [Any]), let record = raw as? [String: Any] else {
            return nil
        }
        guard isVersionOne(record["v"]) else { return nil }
        guard let approvalID = field(record["approvalId"]),
              let actionToken = field(record["actionToken"]),
              let environmentID = field(record["environmentId"]),
              let threadID = field(record["threadId"]),
              let nonce = field(record["nonce"]),
              let decisionName = record["decision"] as? String,
              let decision = WatchApprovalDecision(rawValue: decisionName),
              let issuedAtMs = milliseconds(record["issuedAtMs"])
        else {
            return nil
        }
        let shownTextHash = field(record["shownTextHash"])
        return WatchApprovalReply(
            approvalID: approvalID,
            actionToken: actionToken,
            decision: decision,
            environmentID: environmentID,
            threadID: threadID,
            nonce: nonce,
            issuedAtMs: issuedAtMs,
            shownTextHash: shownTextHash
        )
    }

    private static func field(_ value: Any?) -> String? {
        guard let text = value as? String else { return nil }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.utf16.count <= 256 else { return nil }
        return trimmed
    }

    private static func isVersionOne(_ value: Any?) -> Bool {
        guard let value else { return false }
        if let text = value as? String {
            return text.trimmingCharacters(in: .whitespacesAndNewlines) == "1"
        }
        if let number = value as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() { return false }
            return number.doubleValue == 1
        }
        return false
    }

    private static func milliseconds(_ value: Any?) -> Int64? {
        guard let value else { return nil }
        if let number = value as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() { return nil }
            return wholeMilliseconds(number.doubleValue)
        }
        return nil
    }

    private static func wholeMilliseconds(_ number: Double) -> Int64? {
        guard number.isFinite, number > 0 else { return nil }
        let whole = number.rounded(.towardZero)
        // Stay inside the range every Double integer is exact, which is also inside Int64.
        guard whole == number, whole <= 9_007_199_254_740_992 else { return nil }
        return Int64(whole)
    }
}

public struct WatchApprovalClosedError: Error, Sendable {
    public init() {}
}

public struct WatchApprovalNotWaitingError: Error, Sendable {
    public init() {}
}

public enum WatchApprovalReplyOutcome: Equatable, Sendable {
    case applied(approvalID: String, decision: WatchApprovalDecision)
    case duplicate(approvalID: String)
    case rejectedInvalid(reason: String)
    case rejectedExpired(approvalID: String)
    case closed(approvalID: String)
    case failed(approvalID: String, message: String)

    public var status: String {
        switch self {
        case .applied: return "applied"
        case .duplicate: return "duplicate"
        case .rejectedInvalid: return "rejected_invalid"
        case .rejectedExpired: return "rejected_expired"
        case .closed: return "closed"
        case .failed: return "failed"
        }
    }

    public var acknowledgesAccepted: Bool {
        switch self {
        case .applied, .duplicate, .closed: return true
        case .rejectedInvalid, .rejectedExpired, .failed: return false
        }
    }
}

public actor WatchApprovalReplyHandler {
    private let now: @Sendable () async -> Int64
    private let maxTokenAgeMs: Int64
    private let maxTrackedTokens: Int
    private let onApprovalDecision: @Sendable (WatchApprovalReply) async throws -> Void
    private var appliedOrder: [String] = []
    private var appliedSet: Set<String> = []
    private var appliedNonceOrder: [String] = []
    private var appliedNonces: Set<String> = []
    private var inflight: [String: InflightBox] = [:]

    public init(
        now: @escaping @Sendable () async -> Int64,
        maxTokenAgeMs: Int64 = 600_000,
        maxTrackedTokens: Int = 256,
        onApprovalDecision: @escaping @Sendable (WatchApprovalReply) async throws -> Void
    ) {
        self.now = now
        self.maxTokenAgeMs = maxTokenAgeMs
        self.maxTrackedTokens = maxTrackedTokens
        self.onApprovalDecision = onApprovalDecision
    }

    public func handleReply(_ incoming: WatchIncomingReply) async -> WatchApprovalReplyOutcome {
        guard let reply = WatchApprovalReply.decode(incoming.payload) else {
            return .rejectedInvalid(reason: "malformed_watch_approval_reply")
        }
        if let securityRejection = WatchApprovalSecurityPolicy.validateTransportAndBinding(
            reply: reply,
            transport: incoming.transport
        ) {
            return securityRejection
        }
        let current = await now()
        if reply.issuedAtMs > current {
            if reply.issuedAtMs - current > 60_000 {
                return .rejectedExpired(approvalID: reply.approvalID)
            }
        } else if current - reply.issuedAtMs > maxTokenAgeMs {
            return .rejectedExpired(approvalID: reply.approvalID)
        }
        if appliedSet.contains(reply.actionToken) || appliedNonces.contains(reply.nonce) {
            return .duplicate(approvalID: reply.approvalID)
        }
        if let existing = inflight[reply.actionToken] {
            let outcome = await existing.wait()
            if case .applied = outcome {
                return .duplicate(approvalID: reply.approvalID)
            }
            return outcome
        }
        let box = InflightBox()
        inflight[reply.actionToken] = box
        let outcome = await execute(reply)
        inflight[reply.actionToken] = nil
        switch outcome {
        case .applied, .closed:
            remember(token: reply.actionToken, nonce: reply.nonce)
        case .duplicate, .rejectedInvalid, .rejectedExpired, .failed:
            break
        }
        box.publish(outcome)
        return outcome
    }

    public func hasApplied(_ actionToken: String) -> Bool {
        appliedSet.contains(actionToken)
    }

    private func execute(_ reply: WatchApprovalReply) async -> WatchApprovalReplyOutcome {
        do {
            try await onApprovalDecision(reply)
            return .applied(approvalID: reply.approvalID, decision: reply.decision)
        } catch is WatchApprovalClosedError {
            return .closed(approvalID: reply.approvalID)
        } catch is WatchApprovalLockedError {
            return .failed(approvalID: reply.approvalID, message: "iphone_locked")
        } catch let authErr as WatchApprovalAuthRequiredError {
            return .rejectedInvalid(reason: authErr.reason)
        } catch {
            let message = error.localizedDescription
            return .failed(approvalID: reply.approvalID, message: message.isEmpty ? String(describing: error) : message)
        }
    }

    private func remember(token: String, nonce: String) {
        let limit = max(16, maxTrackedTokens)
        if appliedSet.insert(token).inserted {
            appliedOrder.append(token)
            while appliedOrder.count > limit {
                appliedSet.remove(appliedOrder.removeFirst())
            }
        }
        if appliedNonces.insert(nonce).inserted {
            appliedNonceOrder.append(nonce)
            while appliedNonceOrder.count > limit {
                appliedNonces.remove(appliedNonceOrder.removeFirst())
            }
        }
    }
}

private final class InflightBox: @unchecked Sendable {
    private let lock = NSLock()
    private var waiters: [CheckedContinuation<WatchApprovalReplyOutcome, Never>] = []
    private var value: WatchApprovalReplyOutcome?

    func publish(_ outcome: WatchApprovalReplyOutcome) {
        lock.lock()
        value = outcome
        let pending = waiters
        waiters.removeAll()
        lock.unlock()
        for waiter in pending {
            waiter.resume(returning: outcome)
        }
    }

    func wait() async -> WatchApprovalReplyOutcome {
        await withCheckedContinuation { continuation in
            lock.lock()
            if let value {
                lock.unlock()
                continuation.resume(returning: value)
            } else {
                waiters.append(continuation)
                lock.unlock()
            }
        }
    }
}
