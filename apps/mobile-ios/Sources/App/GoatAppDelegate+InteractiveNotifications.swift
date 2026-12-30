import Foundation
#if canImport(UIKit)
import UIKit
#endif
#if canImport(UserNotifications)
import UserNotifications
#endif

// MARK: - Foreground Presence & Push Suppression (`S5-02`, RN `foregroundNotificationBehavior.ts:70`)

/// Snapshot of the user's current foreground visibility and on-screen conversation, shared safely
/// between `GoatAppRootView` (SwiftUI scene/route state) and `GoatAppDelegate` (`UNUserNotificationCenterDelegate`).
public struct ForegroundPresenceSnapshot: Sendable, Equatable {
    public let isAppActive: Bool
    public let isVisible: Bool
    public let mode: String?
    public let activeThreadIDs: [String]
    public let activeBotID: String?
    public let activeEnvironmentID: String?

    public init(
        isAppActive: Bool = false,
        isVisible: Bool = false,
        mode: String? = nil,
        activeThreadIDs: [String] = [],
        activeBotID: String? = nil,
        activeEnvironmentID: String? = nil
    ) {
        self.isAppActive = isAppActive
        self.isVisible = isVisible
        self.mode = mode
        self.activeThreadIDs = activeThreadIDs
        self.activeBotID = activeBotID
        self.activeEnvironmentID = activeEnvironmentID
    }

    public func toClientPresenceState() -> ClientPresenceState {
        let onScreenThreads = (isAppActive && isVisible) ? activeThreadIDs : []
        return ClientPresenceState(
            focused: isAppActive,
            visible: isVisible,
            mode: mode,
            activeThreadIDs: onScreenThreads
        )
    }
}

/// Process-wide thread-safe store of the latest foreground presence snapshot.
public final class ForegroundPresenceStore: @unchecked Sendable {
    public static let shared = ForegroundPresenceStore()

    private let lock = NSLock()
    private var current = ForegroundPresenceSnapshot()
    private var isLaunchHidden = false

    public init() {}

    /// iOS started the app without a window, and none has been on screen since.
    public var wasLaunchedInBackground: Bool { lock.withLock { isLaunchHidden } }
    public func noteLaunch(inBackground: Bool) { lock.withLock { isLaunchHidden = inBackground } }

    public var snapshot: ForegroundPresenceSnapshot {
        lock.withLock { current }
    }

    public func update(_ next: ForegroundPresenceSnapshot) {
        lock.withLock { current = next; if next.isVisible { isLaunchHidden = false } }
    }

    @discardableResult
    public func setAppLifecycle(active: Bool, visible: Bool) -> ForegroundPresenceSnapshot {
        lock.withLock {
            let next = ForegroundPresenceSnapshot(
                isAppActive: active,
                isVisible: visible,
                mode: current.mode,
                activeThreadIDs: current.activeThreadIDs,
                activeBotID: current.activeBotID,
                activeEnvironmentID: current.activeEnvironmentID
            )
            current = next
            if visible { isLaunchHidden = false }
            return next
        }
    }

    public func reset() {
        lock.withLock { current = ForegroundPresenceSnapshot(); isLaunchHidden = false }
    }
}

/// Presentation outcome for an incoming notification in `willPresent`.
public enum ForegroundNotificationDisposition: Sendable, Equatable {
    case suppress
    case showBannerAndSound
}

/// Pure Swift port of RN `foregroundNotificationBehavior.ts:59-105` (`S5-02`).
public enum ForegroundNotificationPolicy {
    public static func isSettingsTestNotification(
        identifier: String,
        userInfo: [AnyHashable: Any],
        isRemotePush: Bool
    ) -> Bool {
        guard !isRemotePush else { return false }
        guard identifier == SettingsTestNotification.identifier else { return false }
        let payload = flattenedPayload(userInfo)
        let kind = (payload["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        return kind == SettingsTestNotification.kind
    }

    public static func notificationTargetsActiveConversation(
        userInfo: [AnyHashable: Any],
        presence: ForegroundPresenceSnapshot,
        resolveMachine: (String) -> String = { $0 }
    ) -> Bool {
        guard presence.isVisible else { return false }
        let payload = flattenedPayload(userInfo)
        let notifEnv = MultiHostBadgeCoordinator.notificationEnvironmentID(from: userInfo)
        let rawNotifThread = firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"])
        let notifBot = firstNonEmptyString(in: payload, keys: ["botId", "bot_id"])

        var candidateThreadIDs: [String] = []
        var candidateEnvID: String? = notifEnv
        var candidateBotID: String? = notifBot

        if let rawNotifThread {
            candidateThreadIDs.append(rawNotifThread)
            if candidateEnvID == nil {
                candidateEnvID = HostScopedThreadID.environmentID(from: rawNotifThread)
            }
        }
        if let link = GoatDeepLink.fromNotificationUserInfo(userInfo) {
            switch link {
            case .detail(.thread(.existing(let ref))):
                candidateThreadIDs.append(ref.threadId)
                if candidateEnvID == nil && !ref.environmentId.isEmpty {
                    candidateEnvID = ref.environmentId
                }
            case .detail(.goatBot(let botID, let envID)):
                if candidateBotID == nil { candidateBotID = botID }
                if candidateEnvID == nil { candidateEnvID = envID }
            default:
                break
            }
        }

        candidateEnvID = candidateEnvID.map(resolveMachine)
        for activeThread in presence.activeThreadIDs {
            let activeRaw = HostScopedThreadID.rawThreadID(from: activeThread)
            let activeEnv = HostScopedThreadID.environmentID(from: activeThread) ?? presence.activeEnvironmentID
            for notifThread in candidateThreadIDs {
                let targetRaw = HostScopedThreadID.rawThreadID(from: notifThread)
                guard !activeRaw.isEmpty, activeRaw == targetRaw else { continue }
                let targetEnv = HostScopedThreadID.environmentID(from: notifThread).map(resolveMachine) ?? candidateEnvID
                if let activeEnv, !activeEnv.isEmpty, let targetEnv, !targetEnv.isEmpty, activeEnv != targetEnv {
                    continue
                }
                return true
            }
        }

        if let activeBot = presence.activeBotID?.trimmingCharacters(in: .whitespacesAndNewlines), !activeBot.isEmpty,
           let targetBot = candidateBotID?.trimmingCharacters(in: .whitespacesAndNewlines), !targetBot.isEmpty,
           activeBot == targetBot {
            if let activeEnv = presence.activeEnvironmentID, !activeEnv.isEmpty,
               let targetEnv = candidateEnvID, !targetEnv.isEmpty,
               activeEnv != targetEnv {
                return false
            }
            return true
        }

        return false
    }

    public static func evaluate(
        identifier: String,
        userInfo: [AnyHashable: Any],
        isRemotePush: Bool,
        presence: ForegroundPresenceSnapshot,
        resolveMachine: (String) -> String = { $0 }
    ) -> ForegroundNotificationDisposition {
        if GoatDeepLink.isSilentNotificationDismiss(userInfo) {
            return .suppress
        }
        if isSettingsTestNotification(identifier: identifier, userInfo: userInfo, isRemotePush: isRemotePush) {
            return .showBannerAndSound
        }
        if presence.isAppActive {
            return .suppress
        }
        if notificationTargetsActiveConversation(userInfo: userInfo, presence: presence, resolveMachine: resolveMachine) {
            return .suppress
        }
        return .showBannerAndSound
    }

    internal static func flattenedPayload(_ userInfo: [AnyHashable: Any]) -> [String: Any] {
        var out: [String: Any] = [:]
        for containerKey in ["data", "goat"] {
            if let nested = userInfo[containerKey] as? [AnyHashable: Any] {
                for (k, v) in nested {
                    if let key = k as? String { out[key] = v }
                }
            } else if let rawJSON = userInfo[containerKey] as? String,
                      rawJSON.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("{"),
                      let parsed = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
            {
                for (k, v) in parsed { out[k] = v }
            }
        }
        for (k, v) in userInfo {
            if let key = k as? String, key != "aps" { out[key] = v }
        }
        return out
    }

    internal static func firstNonEmptyString(in dict: [String: Any], keys: [String]) -> String? {
        for key in keys {
            if let raw = (dict[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
                return raw
            }
        }
        return nil
    }
}

// MARK: - U-P0-2: Interactive Notification Actions (Quick Reply + Approve / Deny, EN/KO)

public struct GoatNotificationActionCopy: Sendable, Equatable {
    public let replyTitle: String
    public let replySendButtonTitle: String
    public let replyPlaceholder: String
    public let approveTitle: String
    public let denyTitle: String
    public let failureTitle: String
    public let failureBody: String

    public static func resolved(for locale: Locale = GoatL10n.activeLocale) -> GoatNotificationActionCopy {
        func word(_ key: String) -> String { GoatL10n.string(forKey: "phone_alert_" + key, defaultValue: key, locale: locale) }
        return GoatNotificationActionCopy(
            replyTitle: word("action_reply"),
            replySendButtonTitle: word("action_send"),
            replyPlaceholder: word("reply_placeholder"),
            approveTitle: word("action_approve"),
            denyTitle: word("action_deny"),
            failureTitle: "GOAT",
            failureBody: word("answer_not_sent")
        )
    }
}

public struct GoatNotificationActionDescriptor: Sendable, Equatable {
    public let identifier: String
    public let title: String
    public let isTextInput: Bool
    public let textInputButtonTitle: String?
    public let textInputPlaceholder: String?
    public let requiresAuthentication: Bool
    public let isDestructive: Bool
}

public struct GoatNotificationCategoryDescriptor: Sendable, Equatable {
    public let identifier: String
    public let actions: [GoatNotificationActionDescriptor]
}

public struct InteractiveNotificationPayload: Sendable, Equatable {
    public let environmentID: String?
    public let threadID: String?
    public let requestID: String?
    public let alertKind: String

    public init(environmentID: String?, threadID: String?, requestID: String?, alertKind: String) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.requestID = requestID
        self.alertKind = alertKind
    }

    public var scopedThreadID: String? {
        guard let threadID, !threadID.isEmpty else { return nil }
        if HostScopedThreadID.environmentID(from: threadID) != nil {
            return threadID
        }
        if let environmentID, !environmentID.isEmpty {
            return HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)
        }
        return threadID
    }
}

public enum InteractiveNotificationActionOutcome: Sendable, Equatable {
    case ignored
    case accepted
    case queuedOffline
    case rejected(String)
    case failed(String)
    case timedOut
}

/// Interactive notification category catalog and background action dispatcher mirroring Android
/// `NotificationReplyActionReceiver.kt` (`PAR-14`) with EN/KO localization and bounded timeout.
final class NotificationKeyRefusals: @unchecked Sendable {
    private let lock = NSLock()
    private var ids: Set<String> = []
    func insert(_ id: String) { lock.withLock { _ = ids.insert(id) } }
    func remove(_ id: String) -> Bool { lock.withLock { ids.remove(id) != nil } }
}

public enum InteractiveNotificationActionCoordinator {
    /// Replies that were refused because they held a key. The follow-up notification says so, since the text is gone.
    static let keyRefusals = NotificationKeyRefusals()
    /// Replies that were refused because the person has not agreed to the computer's AI provider yet.
    static let consentRefusals = NotificationKeyRefusals()

    static func recoveryID(_ payload: InteractiveNotificationPayload) -> String { payload.requestID ?? payload.threadID ?? "" }

    static func keyRefusalBody(_ locale: Locale) -> String {
        SecretVaultL10n.pick("답장에 키가 들어 있어 보내지 않았고 저장하지도 않았어요. 탭해서 스레드에서 다시 입력하세요.",
                             "Your reply contained a key, so it was not sent or kept. Tap to enter it in the thread.", locale)
    }

    public static let replyActionIdentifier = "si.goat.mobile.action.NOTIFICATION_DIRECT_REPLY"
    public static let approveActionIdentifier = "si.goat.mobile.action.NOTIFICATION_QUICK_APPROVE"
    public static let denyActionIdentifier = "si.goat.mobile.action.NOTIFICATION_QUICK_DENY"

    public static let needsYouApprovalCategoryIdentifier = "GOAT_NEEDS_YOU_APPROVAL"
    public static let needsYouQuestionCategoryIdentifier = "GOAT_NEEDS_YOU_QUESTION"
    public static let needsYouKindCategoryIdentifier = "needs_you"
    public static let updateCategoryIdentifier = "GOAT_UPDATE"
    public static let botReplyCategoryIdentifier = "GOAT_BOT_REPLY"
    public static let botReplyKindCategoryIdentifier = "bot_reply"
    public static let threadReplyCategoryIdentifier = "GOAT_THREAD_REPLY"

    public static let maxOpaqueIDBytes = 256
    public static let maxDirectReplyChars = 16_384
    public static let defaultTimeoutSeconds: TimeInterval = 10.0

    public static func categoryDescriptors(for locale: Locale = GoatL10n.activeLocale) -> [GoatNotificationCategoryDescriptor] {
        let copy = GoatNotificationActionCopy.resolved(for: locale)
        let reply = GoatNotificationActionDescriptor(
            identifier: replyActionIdentifier,
            title: copy.replyTitle,
            isTextInput: true,
            textInputButtonTitle: copy.replySendButtonTitle,
            textInputPlaceholder: copy.replyPlaceholder,
            requiresAuthentication: true,
            isDestructive: false
        )
        let approve = GoatNotificationActionDescriptor(
            identifier: approveActionIdentifier,
            title: copy.approveTitle,
            isTextInput: false,
            textInputButtonTitle: nil,
            textInputPlaceholder: nil,
            requiresAuthentication: true,
            isDestructive: false
        )
        let deny = GoatNotificationActionDescriptor(
            identifier: denyActionIdentifier,
            title: copy.denyTitle,
            isTextInput: false,
            textInputButtonTitle: nil,
            textInputPlaceholder: nil,
            requiresAuthentication: true,
            isDestructive: true
        )
        return [
            GoatNotificationCategoryDescriptor(identifier: needsYouApprovalCategoryIdentifier, actions: [approve, deny]),
            GoatNotificationCategoryDescriptor(identifier: needsYouQuestionCategoryIdentifier, actions: [reply]),
            // A request that is not on screen as a whole is answered in the app.
            GoatNotificationCategoryDescriptor(identifier: needsYouKindCategoryIdentifier, actions: []),
            GoatNotificationCategoryDescriptor(identifier: updateCategoryIdentifier, actions: []),
            GoatNotificationCategoryDescriptor(identifier: botReplyCategoryIdentifier, actions: [reply]),
            GoatNotificationCategoryDescriptor(identifier: botReplyKindCategoryIdentifier, actions: [reply]),
            GoatNotificationCategoryDescriptor(identifier: threadReplyCategoryIdentifier, actions: [reply]),
        ]
    }

    static func hiddenWords(_ category: String) -> String {
        switch category {
        case botReplyCategoryIdentifier, botReplyKindCategoryIdentifier: "hidden_reply"
        case needsYouApprovalCategoryIdentifier, needsYouQuestionCategoryIdentifier, needsYouKindCategoryIdentifier: "hidden_request"
        default: "hidden_unopened"
        }
    }

    #if canImport(UserNotifications)
    public static func buildUNNotificationCategories(for locale: Locale = GoatL10n.activeLocale) -> Set<UNNotificationCategory> {
        let categories = categoryDescriptors(for: locale).map { descriptor -> UNNotificationCategory in
            let actions: [UNNotificationAction] = descriptor.actions.map { action in
                var options: UNNotificationActionOptions = []
                if action.requiresAuthentication { options.insert(.authenticationRequired) }
                if action.isDestructive { options.insert(.destructive) }
                if action.isTextInput {
                    return UNTextInputNotificationAction(
                        identifier: action.identifier,
                        title: action.title,
                        options: options,
                        textInputButtonTitle: action.textInputButtonTitle ?? action.title,
                        textInputPlaceholder: action.textInputPlaceholder ?? ""
                    )
                }
                return UNNotificationAction(identifier: action.identifier, title: action.title, options: options)
            }
            #if os(iOS)
            // What iOS writes when the phone's own setting hides previews on the lock screen.
            return UNNotificationCategory(
                identifier: descriptor.identifier,
                actions: actions,
                intentIdentifiers: [],
                hiddenPreviewsBodyPlaceholder: GoatL10n.string(
                    forKey: "phone_alert_" + hiddenWords(descriptor.identifier), defaultValue: "GOAT", locale: locale
                ),
                options: []
            )
            #else
            return UNNotificationCategory(identifier: descriptor.identifier, actions: actions, intentIdentifiers: [], options: [])
            #endif
        }
        return Set(categories)
    }

    public static func registerCategoriesIfAvailable(locale: Locale = GoatL10n.activeLocale) {
        guard Bundle.main.bundleURL.pathExtension == "app",
              NSClassFromString("XCTestCase") == nil
        else {
            return
        }
        UNUserNotificationCenter.current().setNotificationCategories(buildUNNotificationCategories(for: locale))
    }

    public static func postFailureRecoveryNotificationIfAvailable(
        payload: InteractiveNotificationPayload,
        locale: Locale = GoatL10n.activeLocale
    ) {
        guard Bundle.main.bundleURL.pathExtension == "app",
              NSClassFromString("XCTestCase") == nil
        else {
            return
        }
        let copy = GoatNotificationActionCopy.resolved(for: locale)
        let content = UNMutableNotificationContent()
        content.title = copy.failureTitle
        content.body = keyRefusals.remove(recoveryID(payload)) ? keyRefusalBody(locale)
            : consentRefusals.remove(recoveryID(payload)) ? AppStoreComplianceL10n.replyNeedsConsent(locale) : copy.failureBody
        content.sound = .default
        var info: [String: Any] = ["kind": payload.alertKind.isEmpty ? "needs_you" : payload.alertKind]
        if let envID = payload.environmentID { info["environmentId"] = envID }
        if let threadID = payload.threadID { info["threadId"] = threadID }
        if let requestID = payload.requestID { info["requestId"] = requestID }
        content.userInfo = info
        let id = "goat-action-recovery-\(payload.requestID == nil && payload.threadID == nil ? UUID().uuidString : recoveryID(payload))"
        let req = UNNotificationRequest(identifier: id, content: content, trigger: nil)
        UNUserNotificationCenter.current().add(req, withCompletionHandler: nil)
    }
    #endif

    public static func validOpaqueID(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.utf8.count <= maxOpaqueIDBytes else { return nil }
        let invalidScalar = trimmed.unicodeScalars.contains { scalar in
            scalar.value <= 0x20 || scalar.value == 0x7F
                || (scalar.value >= 0x80 && scalar.value <= 0x9F)
                || scalar.value == 0x2028 || scalar.value == 0x2029
                || CharacterSet.whitespacesAndNewlines.contains(scalar)
        }
        guard !invalidScalar else { return nil }
        let decoded = trimmed.removingPercentEncoding ?? trimmed
        for candidate in [trimmed, decoded] {
            if candidate.contains("..") {
                return nil
            }
            let parts = candidate.components(separatedBy: "::")
            if parts.contains(where: { $0.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains("..") }) {
                return nil
            }
        }
        return trimmed
    }

    public static func sanitizeReplyText(_ raw: String?) -> String? {
        guard let raw, !raw.isEmpty else { return nil }
        var filtered = ""
        filtered.unicodeScalars.reserveCapacity(min(raw.unicodeScalars.count, maxDirectReplyChars))
        for scalar in raw.unicodeScalars {
            if scalar.value == 0 { continue }
            let isAllowedWhitespace = scalar == "\n" || scalar == "\r" || scalar == "\t"
            let isControl = (scalar.value < 0x20 && !isAllowedWhitespace)
                || scalar.value == 0x7F
                || (scalar.value >= 0x80 && scalar.value <= 0x9F)
            if isControl { continue }
            filtered.unicodeScalars.append(scalar)
        }
        let normalized = filtered
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return nil }
        if normalized.count > maxDirectReplyChars {
            return String(normalized.prefix(maxDirectReplyChars))
        }
        return normalized
    }

    public static func extractPayload(from userInfo: [AnyHashable: Any]) -> InteractiveNotificationPayload {
        let flat = ForegroundNotificationPolicy.flattenedPayload(userInfo)
        let rawThread = validOpaqueID(ForegroundNotificationPolicy.firstNonEmptyString(in: flat, keys: ["threadId", "thread_id"]))
        let directEnv = validOpaqueID(
            ForegroundNotificationPolicy.firstNonEmptyString(
                in: flat,
                keys: ["environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id"]
            )
        )
        let scopedEnv = rawThread.flatMap { HostScopedThreadID.environmentID(from: $0) }.flatMap(validOpaqueID)
        let requestID = validOpaqueID(
            ForegroundNotificationPolicy.firstNonEmptyString(
                in: flat,
                keys: ["requestId", "request_id", "decisionId", "decision_id"]
            )
        )
        let kind = (ForegroundNotificationPolicy.firstNonEmptyString(in: flat, keys: ["kind", "type", "category"]) ?? "")
            .lowercased()
        return InteractiveNotificationPayload(
            environmentID: directEnv ?? scopedEnv,
            threadID: rawThread,
            requestID: requestID,
            alertKind: kind
        )
    }

    public static func isInteractiveAction(_ actionIdentifier: String) -> Bool {
        actionIdentifier == replyActionIdentifier
            || actionIdentifier == approveActionIdentifier
            || actionIdentifier == denyActionIdentifier
    }

    /// Executes an interactive Quick Reply, Approve, or Deny action with bounded timeout.
    /// Quick-approve fails closed unless backed by a verified single-use `ApprovalAlertReceipt`.
    public static func handleAction(
        actionIdentifier: String,
        userText: String?,
        userInfo: [AnyHashable: Any],
        client: any GoatCoreClientProtocol,
        provenance: NotificationApprovalProvenance = .unverified,
        timeoutSeconds: TimeInterval = defaultTimeoutSeconds
    ) async -> InteractiveNotificationActionOutcome {
        await handleAction(
            actionIdentifier: actionIdentifier,
            userText: userText,
            payload: extractPayload(from: userInfo),
            client: client,
            provenance: provenance,
            timeoutSeconds: timeoutSeconds
        )
    }

    /// Sendable-safe overload executing an interactive notification action from a pre-extracted
    /// `InteractiveNotificationPayload` (avoids capturing non-Sendable `[AnyHashable: Any]` across `Task`).
    /// When `delivery` and `ledger` are supplied, single-use receipts are validated (non-consuming)
    /// before dialing a cold/quiesced host, and atomically consumed only after connection + live verification.
    public static func handleAction(
        actionIdentifier: String,
        userText: String?,
        payload: InteractiveNotificationPayload,
        client: any GoatCoreClientProtocol,
        provenance: NotificationApprovalProvenance = .unverified,
        delivery: NotificationDeliveryContext? = nil,
        ledger: ApprovalAlertReceiptLedger? = nil,
        timeoutSeconds: TimeInterval = defaultTimeoutSeconds
    ) async -> InteractiveNotificationActionOutcome {
        guard isInteractiveAction(actionIdentifier) else { return .ignored }
        let rawPayload = payload
        var payload = payload
        let liveClient = await LiveGoatCoreClient.resolveLiveClient(from: client)
        if let live = liveClient {
            payload = payload.resolvingPushMachine(live.pairedEnvironmentID(forPushMachine:))
        }
        let clampedTimeout = max(0.05, timeoutSeconds)
        let dialBudgetSeconds = min(max(0.05, clampedTimeout * 0.65), 7.0)

        if actionIdentifier == approveActionIdentifier || actionIdentifier == denyActionIdentifier {
            guard let requestID = payload.requestID else {
                return .rejected("Missing requestId for approval action.")
            }
            let isApprove = (actionIdentifier == approveActionIdentifier)
            // Step 1: Validate receipt BEFORE any network dial so forged/expired alerts never trigger a dial,
            // and never consume the single-use receipt before the host is reachable and verified.
            let validatedProvenance: NotificationApprovalProvenance = if let delivery {
                NotificationActionSecurityGuard.validateDeliveryReceipt(delivery: delivery, payload: rawPayload, ledger: ledger)
            } else {
                provenance
            }
            guard case .verified(let receipt) = validatedProvenance else {
                return .rejected("Unverified approval notification; open GOAT to review.")
            }
            guard receipt.requestID == requestID,
                  receipt.categoryIdentifier == needsYouApprovalCategoryIdentifier else {
                return .rejected("Approval receipt does not match notification target.")
            }
            let action: InboxDecisionAction = isApprove ? .approve : .deny
            return await runWithTimeout(seconds: clampedTimeout) { [payload] in
                do {
                    if let live = liveClient, let envID = payload.environmentID, !envID.isEmpty {
                        let connected = await live.ensureConnectedForExplicitTarget(envID, timeout: .seconds(dialBudgetSeconds))
                        guard connected == .ready else {
                            return .failed(GoatCoreError.environmentOffline(environmentID: envID).localizedDescription)
                        }
                    }
                    let decisionID = await InboxAnswerRef.decisionID(
                        environmentID: payload.environmentID, threadID: payload.threadID, requestID: requestID, for: client
                    )
                    if isApprove, let live = liveClient {
                        if let refusal = await NotificationActionSecurityGuard.verifyFreshApprovalOnLiveClient(
                            receipt: receipt,
                            payload: payload,
                            requestID: requestID,
                            decisionID: decisionID,
                            live: live
                        ) {
                            return .rejected(refusal)
                        }
                    }
                    guard !Task.isCancelled else { return .timedOut }
                    // Step 2: Atomically consume the single-use receipt immediately before sending the decision.
                    if let delivery {
                        guard case .verified = NotificationActionSecurityGuard.claimDeliveryReceipt(
                            delivery: delivery, payload: rawPayload, ledger: ledger
                        ) else {
                            return .rejected("Approval notification receipt expired or already consumed.")
                        }
                    }
                    if isApprove, let live = liveClient {
                        try await live.resolveDecision(decisionID: decisionID, action: .approve, queuesOffline: false)
                        return .accepted
                    }
                    try await client.resolveDecision(decisionID: decisionID, action: action)
                    return .accepted
                } catch {
                    // LiveGoatCoreClient.resolveDecision returns normally when it enqueues an offline approval;
                    // a thrown error (including environmentOffline) means nothing was persisted (C-Gate R1 #4).
                    return .failed(error.localizedDescription)
                }
            }
        }

        guard let cleanReply = sanitizeReplyText(userText) else {
            return .rejected("Reply text is empty.")
        }
        // A notification cannot ask first, so a key is never sent or queued from here.
        guard !ComposerSecretScanner.containsSecret(cleanReply) else {
            keyRefusals.insert(recoveryID(payload))
            return .rejected("The reply contains a key. Open the thread to send it.")
        }
        return await runWithTimeout(seconds: clampedTimeout) { [payload] in
            if let live = liveClient, let envID = payload.environmentID, !envID.isEmpty {
                // Without a connection the reply waits in the outbox. One that is open and does not answer gets nothing.
                if await live.ensureConnectedForExplicitTarget(envID, timeout: .seconds(dialBudgetSeconds)) == .unproven {
                    return Task.isCancelled ? .timedOut : .failed(GoatCoreError.environmentOffline(environmentID: envID).localizedDescription)
                }
            }
            // Nor can it ask about the AI provider that would get the words.
            guard await agreedToAIProvider(of: payload, client: client) else {
                consentRefusals.insert(recoveryID(payload))
                return .rejected("Open the thread to agree to the AI provider first.")
            }
            guard !Task.isCancelled else { return .timedOut }
            do {
                if let requestID = payload.requestID {
                    let decisionID = await InboxAnswerRef.decisionID(
                        environmentID: payload.environmentID, threadID: payload.threadID, requestID: requestID, for: client
                    )
                    try Task.checkCancellation()
                    try await client.answerDecision(decisionID: decisionID, answer: cleanReply)
                    return .accepted
                }
                guard let scopedThread = payload.scopedThreadID else {
                    return .rejected("Missing threadId or requestId for direct reply.")
                }
                do {
                    _ = try await client.sendMessage(threadID: scopedThread, text: cleanReply)
                    return .accepted
                } catch GoatCoreError.environmentOffline {
                    _ = try await client.queueOutboxMessage(threadID: scopedThread, text: cleanReply, attachments: [])
                    return .queuedOffline
                }
            } catch {
                return .failed(error.localizedDescription)
            }
        }
    }

    @MainActor
    private static func agreedToAIProvider(of payload: InteractiveNotificationPayload, client: any GoatCoreClientProtocol) async -> Bool {
        guard AIDataConsentGate.shared.isRequired else { return true }
        guard let threadID = payload.scopedThreadID else { return false }
        let provider = await ThreadAIProvider.find(threadID: threadID, computerID: payload.environmentID, client: client)
        return AIDataConsentGate.shared.allowsWithoutAsking(provider?.recipient)
    }

    private static func runWithTimeout(
        seconds: TimeInterval,
        operation: @escaping @Sendable () async -> InteractiveNotificationActionOutcome
    ) async -> InteractiveNotificationActionOutcome {
        await withTaskGroup(of: InteractiveNotificationActionOutcome.self) { group in
            group.addTask { await operation() }
            group.addTask {
                try? await Task.sleep(for: .seconds(seconds))
                return .timedOut
            }
            let first = await group.next() ?? .timedOut
            group.cancelAll()
            return first
        }
    }
}

// MARK: - U-P0-11: Universal Links UserActivity Router

public enum UniversalLinkActivityRouter {
    @discardableResult
    public static func handle(
        userActivity: NSUserActivity,
        allowedHosts: Set<String> = GoatDeepLink.universalLinkAllowedHosts,
        deliver: (GoatDeepLink) -> Void
    ) -> Bool {
        guard userActivity.activityType == NSUserActivityTypeBrowsingWeb,
              let webpageURL = userActivity.webpageURL,
              let link = GoatDeepLink.parseUniversalLink(webpageURL, allowedHosts: allowedHosts)
        else {
            return false
        }
        deliver(link)
        return true
    }
}
