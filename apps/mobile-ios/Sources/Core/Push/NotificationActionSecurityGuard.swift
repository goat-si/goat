import Foundation

/// OS-authenticated provenance for an approval notification quick-action.
/// Never derived from untrusted `userInfo` booleans.
public enum NotificationApprovalProvenance: Sendable, Equatable {
    case verified(ApprovalAlertReceipt)
    case unverified
}

/// Delivery metadata captured directly from `UNNotificationResponse` by `GoatAppDelegate`.
public struct NotificationDeliveryContext: Sendable, Equatable {
    public let isRemotePush: Bool
    public let notificationIdentifier: String
    public let categoryIdentifier: String
    public let shownTitle: String
    public let shownSubtitle: String
    public let shownBody: String
    public let receiptID: String?
    public let eventID: String?

    public init(
        isRemotePush: Bool,
        notificationIdentifier: String,
        categoryIdentifier: String,
        shownTitle: String,
        shownSubtitle: String,
        shownBody: String,
        receiptID: String?,
        eventID: String?
    ) {
        self.isRemotePush = isRemotePush
        self.notificationIdentifier = notificationIdentifier
        self.categoryIdentifier = categoryIdentifier
        self.shownTitle = shownTitle
        self.shownSubtitle = shownSubtitle
        self.shownBody = shownBody
        self.receiptID = receiptID
        self.eventID = eventID
    }
}

/// Exact canonical comparison between a verified notification's displayed content and a freshly
/// fetched `InboxDecisionItem`.
///
/// Uses the exact same 7-field policy (`title`, `summary`, `approval.detail`, `approval.reason`,
/// `approval.appName`, `approval.externalSendWarning`, `escalation.reason`), visible-scalar rules,
/// and newline marker (`⏎`) as `LiveActivityApprovalPolicy` — with **EXACT canonical equality**
/// (ZERO substring/prefix/suffix containment).
public enum NotificationApprovalCanonical {
    /// Normalizes a single displayed notification string with the exact visible-scalar rules of
    /// `LiveActivityApprovalPolicy.text(of:)`, returning `nil` if any control/bidi/ignorable scalar
    /// or literal `⏎` is present.
    public static func normalizedVisibleField(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let blank = CharacterSet(charactersIn: " \t\r\n")
        let trimmed = raw.trimmingCharacters(in: blank)
        guard !trimmed.isEmpty, !trimmed.contains("⏎") else { return nil }
        let lines = trimmed.split(separator: "\n", omittingEmptySubsequences: false)
        guard lines.allSatisfy({ $0.unicodeScalars.allSatisfy(LiveActivityApprovalPolicy.isVisibleScalar) }) else {
            return nil
        }
        return lines.joined(separator: " ⏎ ")
    }

    /// Exact localized catalog strings for `phone_alert_status_approval` produced by
    /// `PhoneAlertPresentation.make` for approval notifications (`Localizable.xcstrings`).
    public static var allowedApprovalSubtitles: Set<String> {
        var allowed: Set<String> = [
            "Approval needed",
            "Genehmigung nötig",
            "Requiere aprobación",
            "Approbation requise",
            "承認が必要",
            "승인 필요",
            "Aprovação necessária",
            "Нужно одобрение",
            "需要批准",
            "phone_alert_status_approval",
        ]
        #if SWIFT_PACKAGE
        let localized = NSLocalizedString("phone_alert_status_approval", bundle: .module, comment: "")
        #else
        let localized = NSLocalizedString("phone_alert_status_approval", comment: "")
        #endif
        if let clean = normalizedVisibleField(localized) {
            allowed.insert(clean)
        }
        return allowed
    }

    /// Returns `true` ONLY when every displayed notification field (`shownTitle`, `shownSubtitle`,
    /// `shownBody`) passes visible-scalar validation (zero control/bidi/ignorable/`⏎` scalars),
    /// `shownSubtitle` is empty or an exact localized `phone_alert_status_approval` status label,
    /// AND `(shownTitle, shownBody)` matches the exact canonical `LiveActivityApprovalPolicy` text
    /// without missing, added, shortened, or altered fields.
    public static func matchesExact(
        shownTitle: String,
        shownSubtitle: String,
        shownBody: String,
        freshApproval: AgentActivityApproval,
        freshThreadTitle: String? = nil
    ) -> Bool {
        guard let canonicalBody = normalizedVisibleField(shownBody) else { return false }
        if !shownSubtitle.isEmpty {
            guard let canonicalSubtitle = normalizedVisibleField(shownSubtitle),
                  allowedApprovalSubtitles.contains(canonicalSubtitle) else {
                return false
            }
        }
        let expected = freshApproval.text
        if shownTitle.isEmpty {
            return canonicalBody == expected
        }
        // Always validate `shownTitle` visible scalars — never early-return before checking title.
        guard let canonicalTitle = normalizedVisibleField(shownTitle) else { return false }
        if canonicalBody == expected {
            if canonicalTitle == expected || canonicalTitle == "GOAT" {
                return true
            }
            if let freshThreadTitle,
               let canonicalThreadTitle = normalizedVisibleField(freshThreadTitle),
               canonicalTitle == canonicalThreadTitle {
                return true
            }
            return false
        }
        // Match the exact deduplicating `" · "` field boundary of `LiveActivityApprovalPolicy.text(of:)`.
        return "\(canonicalTitle) · \(canonicalBody)" == expected
    }
}

/// Enforces end-to-end provenance, single-use receipt claim, expiry, and fresh host re-verification
/// for iOS notification quick-approve actions (P1-4 / P0-1 defense in depth).
public enum NotificationActionSecurityGuard {
    /// Non-consuming validation of a delivery receipt prior to dialing on a cold/quiesced wake.
    /// Rejects forged, mismatched, expired, or already-consumed alerts without burning the receipt.
    public static func validateDeliveryReceipt(
        delivery: NotificationDeliveryContext,
        payload: InteractiveNotificationPayload,
        ledger: ApprovalAlertReceiptLedger?,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> NotificationApprovalProvenance {
        guard delivery.categoryIdentifier == InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
              let requestID = payload.requestID,
              let ledger
        else { return .unverified }
        let expectedSource: ApprovalAlertSource = delivery.isRemotePush ? .sealedPush : .localHostFrame
        let rawThread = payload.threadID.map { HostScopedThreadID.rawThreadID(from: $0) }
        let result = ledger.validate(
            receiptID: delivery.receiptID,
            expectedSource: expectedSource,
            notificationIdentifier: delivery.notificationIdentifier,
            eventID: delivery.eventID,
            environmentID: payload.environmentID,
            threadID: rawThread,
            requestID: requestID,
            categoryIdentifier: delivery.categoryIdentifier,
            shownTitle: delivery.shownTitle,
            shownSubtitle: delivery.shownSubtitle,
            shownBody: delivery.shownBody,
            nowMs: nowMs
        )
        if case .claimed(let receipt) = result {
            return .verified(receipt)
        }
        return .unverified
    }

    /// Claims a durable single-use receipt matching the exact OS delivery context (`trigger`,
    /// `request.identifier`, `eventID`, `environmentID`, `threadID`, `requestID`, `category`,
    /// `title`, `subtitle`, `body`).
    public static func claimDeliveryReceipt(
        delivery: NotificationDeliveryContext,
        payload: InteractiveNotificationPayload,
        ledger: ApprovalAlertReceiptLedger?,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> NotificationApprovalProvenance {
        guard delivery.categoryIdentifier == InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
              let requestID = payload.requestID,
              let ledger
        else { return .unverified }
        let expectedSource: ApprovalAlertSource = delivery.isRemotePush ? .sealedPush : .localHostFrame
        let rawThread = payload.threadID.map { HostScopedThreadID.rawThreadID(from: $0) }
        let result = ledger.claim(
            receiptID: delivery.receiptID,
            expectedSource: expectedSource,
            notificationIdentifier: delivery.notificationIdentifier,
            eventID: delivery.eventID,
            environmentID: payload.environmentID,
            threadID: rawThread,
            requestID: requestID,
            categoryIdentifier: delivery.categoryIdentifier,
            shownTitle: delivery.shownTitle,
            shownSubtitle: delivery.shownSubtitle,
            shownBody: delivery.shownBody,
            nowMs: nowMs
        )
        if case .claimed(let receipt) = result {
            return .verified(receipt)
        }
        return .unverified
    }

    /// Validates a claimed receipt against live host state on `LiveGoatCoreClient` before sending
    /// an approval: resolves the exact live request target, checks `!hidesInboxRequests`, validates
    /// all `LiveActivityApprovalPolicy` invariants (`!requiresBiometricApproval`, `!isIncomplete`,
    /// `!routedToParent`, `canOperate`, `!isPaused`, single open approval), and requires exact
    /// canonical 7-field equality against the verified notification content.
    static func verifyFreshApprovalOnLiveClient(
        receipt: ApprovalAlertReceipt,
        payload: InteractiveNotificationPayload,
        requestID: String,
        decisionID: String,
        live: LiveGoatCoreClient
    ) async -> String? {
        guard let envID = payload.environmentID, !envID.isEmpty,
              let rawThread = payload.threadID.map({ HostScopedThreadID.rawThreadID(from: $0) }), !rawThread.isEmpty
        else {
            return "Missing environment or thread for live approval verification."
        }
        guard !live.hidesInboxRequests(environmentID: envID) else {
            return "Inbox list is incomplete; open GOAT to approve."
        }
        guard live.isAttached(environmentID: envID) else {
            return "Computer is offline; open GOAT to approve."
        }
        // On a cold or quiesced lock-screen wake the socket just connected and may not have received
        // its inbox snapshot yet: ask the host for a fresh inbox list before resolving the target.
        await live.refreshFreshInboxIfNeeded(environmentID: envID, requestID: requestID)
        let target: LiveGoatCoreClient.InboxRPCTarget
        do {
            target = try await live.readyInboxRPCTarget(decisionID: decisionID)
        } catch {
            return "Pending approval could not be verified on the computer."
        }
        guard target.requestID == requestID else {
            return "Pending approval changed since notification was delivered."
        }
        let items = live.frames.liveInboxItems(environmentID: target.environmentID)
        if let found = LiveActivityApprovalPolicy.approval(in: items, environmentID: target.environmentID, threadID: target.rawThreadID) {
            guard NotificationApprovalCanonical.matchesExact(
                shownTitle: receipt.shownTitle,
                shownSubtitle: receipt.shownSubtitle,
                shownBody: receipt.shownBody,
                freshApproval: found.approval,
                freshThreadTitle: found.item.threadTitle
            ) else {
                return "Approval details changed since notification was shown; open GOAT to review."
            }
            return nil
        }
        // Hub-relayed or summary item whose full prompt lives in the thread: locate the exact row
        // via `currentInboxFleet`, verify single-open-approval ambiguity on that thread, load full
        // details via `loadInboxRequest` when incomplete, and enforce all `LiveActivityApprovalPolicy`
        // predicates + exact 7-field canonical comparison.
        let asked = InboxAnswerRef(decisionID: decisionID).wanted
        guard let row = try? live.frames.currentInboxFleet.find(wanted: asked),
              row.requestId == requestID,
              let listed = live.frames.liveInboxItems(environmentID: row.environmentId).first(where: { $0.id == row.itemId })
        else {
            return "Approval is unavailable, requires biometric verification, or cannot be verified whole."
        }
        let sameThreadItems = items.filter {
            $0.machineID == listed.machineID && $0.threadID == listed.threadID
        }
        guard sameThreadItems.count == 1 else {
            return "Multiple open requests on this thread; open GOAT to review."
        }
        let access = live.inboxRequestAccess(for: listed)
        let candidate: InboxDecisionItem
        if listed.isIncomplete || row.readiness == .needsLoading {
            guard access.canOperate, !listed.isPaused, !listed.routedToParent, !listed.requiresBiometricApproval else {
                return "Approval requires review or biometric verification in GOAT."
            }
            let route = InboxViewModel.threadRoute(of: listed)
            guard let loaded = try? await live.loadInboxRequest(
                for: listed, threadID: route.threadID, machineID: route.machineID, keeping: nil, answered: []
            ), loaded.requestID == requestID, loaded.readiness == .ready else {
                return "Pending approval could not be verified whole on the computer."
            }
            candidate = loaded.filling(listed).answerable(access.canOperate)
        } else {
            candidate = listed
        }
        guard candidate.kind == .approval,
              let request = candidate.approval, request.isLive,
              candidate.canOperate, !candidate.isPaused, !candidate.isIncomplete,
              !candidate.routedToParent, !candidate.requiresBiometricApproval,
              request.options.contains(where: { $0.decision == .accept }),
              request.options.contains(where: { $0.decision == .decline }),
              let canonicalText = LiveActivityApprovalPolicy.text(of: candidate)
        else {
            return "Approval is unavailable, requires biometric verification, or cannot be verified whole."
        }
        let freshApproval = AgentActivityApproval(itemID: candidate.id, text: canonicalText)
        guard NotificationApprovalCanonical.matchesExact(
            shownTitle: receipt.shownTitle,
            shownSubtitle: receipt.shownSubtitle,
            shownBody: receipt.shownBody,
            freshApproval: freshApproval,
            freshThreadTitle: candidate.threadTitle
        ) else {
            return "Approval details changed since notification was shown; open GOAT to review."
        }
        return nil
    }
}
