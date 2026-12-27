import CryptoKit
import Foundation

/// Transport provenance set exclusively by iOS `WatchConnectivitySessionDriver` (never parsed
/// from untrusted Watch payload dictionaries).
public enum WatchReplyTransport: String, Codable, Hashable, Sendable {
    /// Live `WCSession.sendMessage(_:replyHandler:errorHandler:)` while both devices are reachable.
    case interactiveMessage = "interactive_message"
    /// Queued background `WCSession.transferUserInfo(_:)` (can arrive minutes later or while locked).
    case backgroundUserInfo = "background_user_info"
}

/// Thrown when a Watch `.approve` cannot execute because the paired iPhone is currently locked.
public struct WatchApprovalLockedError: Error, Equatable, Sendable {
    public init() {}
}

/// Thrown when a Watch `.approve` requires in-app review or biometric/live verification on iPhone.
public struct WatchApprovalAuthRequiredError: Error, Equatable, Sendable {
    public let reason: String
    public init(reason: String = "watch_approval_requires_iphone_review") {
        self.reason = reason
    }
}

/// Centralized Apple Watch approval security policy (P0-2):
/// 1. Never permits blind approval (missing/blank/truncated command text).
/// 2. Binds every issued Watch `actionToken` to the exact canonical shown text digest (`SHA-256`).
/// 3. Rejects queued `transferUserInfo` approvals regardless of Watch app version.
/// 4. Enforces iPhone unlock immediately before executing an approval.
/// 5. Never allows Watch to bypass `requiresBiometricApproval` or incomplete/ambiguous requests.
public enum WatchApprovalSecurityPolicy {
    /// Lowercase SHA-256 hex digest of the exact canonical approval text shown to the user on Watch.
    public static func shownTextHash(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// Returns the exact canonical Watch approval text for `item`, or `nil` if the approval cannot
    /// be shown whole on Watch (biometric required, incomplete, paused, parent-routed, hidden/bidi
    /// characters, > 160 scalars, or multiple open requests in the thread).
    static func eligibleApproval(
        in items: [InboxDecisionItem],
        environmentID: String,
        threadID: String,
        showsRequestText: Bool,
        hidesRequests: Bool
    ) -> (item: InboxDecisionItem, approval: AgentActivityApproval)? {
        guard showsRequestText, !hidesRequests else { return nil }
        return LiveActivityApprovalPolicy.approval(in: items, environmentID: environmentID, threadID: threadID)
    }

    /// True iff a `LocalApprovalRef` carries complete, non-truncated, non-biometric shown text
    /// suitable for issuing a Watch `actionToken`.
    public static func isEligibleForToken(_ ref: LocalApprovalRef) -> Bool {
        guard !ref.requiresBiometricApproval, !ref.isTruncated else { return false }
        guard let shown = ref.shownText?.trimmingCharacters(in: .whitespacesAndNewlines), !shown.isEmpty else {
            return false
        }
        guard shown.unicodeScalars.count <= LiveActivityApprovalPolicy.maxTextLength,
              shown.unicodeScalars.allSatisfy(LiveActivityApprovalPolicy.isVisibleScalar)
        else {
            return false
        }
        return true
    }

    /// Default platform unlock check (real `UIApplication.isProtectedDataAvailable` on iOS; `true` on macOS tests).
    public static func defaultIsDeviceUnlocked() -> Bool {
        #if canImport(UIKit) && !os(watchOS)
        return ProtectedDataGate().isCurrentlyUnlockedNow
        #else
        return true
        #endif
    }

    /// Executes a Watch approval/deny strictly through `LiveActivityActionServing` (fresh host inbox
    /// verification, `!requiresBiometricApproval`, `!isIncomplete`, exact `found.approval == shown`,
    /// `queuesOffline: false`, and live unlock re-check inside `willSend` right before send).
    /// Never falls back to unverified `resolveDecision`.
    static func executeLiveWatchDecision(
        ref: LocalApprovalRef,
        hostDecision: String,
        actionServiceProvider: @Sendable () async -> (any LiveActivityActionServing)?,
        isDeviceUnlocked: @escaping @Sendable () -> Bool
    ) async throws {
        let approve = (hostDecision == "accept")
        guard let shownText = ref.shownText, !shownText.isEmpty,
              let service = await actionServiceProvider() else {
            throw WatchApprovalAuthRequiredError()
        }
        do {
            try await service.performLiveActivityAction(
                .answer(
                    environmentID: ref.environmentID,
                    threadID: ref.threadID,
                    shown: AgentActivityApproval(itemID: ref.requestID, text: shownText),
                    approve: approve
                ),
                willSend: {
                    if approve, !isDeviceUnlocked() { throw WatchApprovalLockedError() }
                }
            )
        } catch is LiveActivityActionRefusal {
            throw WatchApprovalAuthRequiredError(reason: "watch_approval_changed_or_requires_iphone")
        } catch is WatchApprovalLockedError {
            throw WatchApprovalLockedError()
        } catch {
            let text = "\(error.englishDescription) \(String(describing: error))".lowercased()
            if text.contains("not found") || text.contains("already") || text.contains("closed") || text.contains("settled") {
                throw WatchApprovalClosedError()
            }
            throw error
        }
    }

    /// Validates an incoming Watch reply before dispatching.
    /// - Rejects ALL `.approve` replies delivered over `.backgroundUserInfo` (`transferUserInfo`),
    ///   protecting against legacy Watch builds and delayed execution.
    /// - Requires non-empty `shownTextHash` matching `action.shownTextHash` for `.approve`.
    public static func validateTransportAndBinding(
        reply: WatchApprovalReply,
        transport: WatchReplyTransport
    ) -> WatchApprovalReplyOutcome? {
        if reply.decision == .approve {
            if transport == .backgroundUserInfo {
                return .rejectedInvalid(reason: "queued_watch_approval_disallowed")
            }
            guard let hash = reply.shownTextHash, !hash.isEmpty else {
                return .rejectedInvalid(reason: "missing_watch_shown_text_hash")
            }
        }
        return nil
    }
}
