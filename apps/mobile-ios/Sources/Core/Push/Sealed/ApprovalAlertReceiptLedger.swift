import CryptoKit
import Foundation
import Security

/// Origin of a quick-approvable notification, matched strictly against the OS trigger
/// (`UNPushNotificationTrigger` vs local request) — never inferred from untrusted `userInfo` booleans.
public enum ApprovalAlertSource: String, Codable, Sendable, Equatable {
    case sealedPush = "sealed_push"
    case localHostFrame = "local_host_frame"
}

/// Durable single-use provenance receipt written ONLY by `NotificationService` (after AEAD open +
/// replay admission) or the main app's local `PhoneAlertCoordinator` poster (after receiving an
/// authenticated Pen `HostFrame::PhoneAlert`).
///
/// Binds every delivery identity and content field (`receiptID`, `source`, `notificationIdentifier`,
/// `eventID`, `environmentID`, `threadID`, `requestID`, `categoryIdentifier`, `shownTitle`,
/// `shownSubtitle`, `shownBody`, `expiresAtMs`) so forged, unsealed, timed-out, or replayed
/// notifications can never authorize quick-approve.
public struct ApprovalAlertReceipt: Codable, Sendable, Equatable {
    public static let userInfoReceiptIDKey = "goatReceiptId"
    public static let defaultLocalTTLMs: Int64 = 15 * 60 * 1000

    public let receiptID: String
    public let source: ApprovalAlertSource
    public let notificationIdentifier: String
    public let eventID: String
    public let environmentID: String
    public let threadID: String
    public let requestID: String
    public let categoryIdentifier: String
    public let shownTitle: String
    public let shownSubtitle: String
    public let shownBody: String
    public let issuedAtMs: Int64
    public let expiresAtMs: Int64
    public var consumed: Bool

    public init(
        receiptID: String,
        source: ApprovalAlertSource,
        notificationIdentifier: String,
        eventID: String,
        environmentID: String,
        threadID: String,
        requestID: String,
        categoryIdentifier: String,
        shownTitle: String,
        shownSubtitle: String,
        shownBody: String,
        issuedAtMs: Int64,
        expiresAtMs: Int64,
        consumed: Bool = false
    ) {
        self.receiptID = receiptID
        self.source = source
        self.notificationIdentifier = notificationIdentifier
        self.eventID = eventID
        self.environmentID = environmentID
        self.threadID = threadID
        self.requestID = requestID
        self.categoryIdentifier = categoryIdentifier
        self.shownTitle = shownTitle
        self.shownSubtitle = shownSubtitle
        self.shownBody = shownBody
        self.issuedAtMs = issuedAtMs
        self.expiresAtMs = expiresAtMs
        self.consumed = consumed
    }

    public static func generateReceiptID() -> String? {
        var bytes = [UInt8](repeating: 0, count: 16)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else {
            return nil
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }
}

public enum ApprovalAlertReceiptClaimResult: Sendable, Equatable {
    case claimed(ApprovalAlertReceipt)
    case rejected(String)
}

/// Cross-process (App Group `PushSeal/approval_receipts.json`) or in-memory single-use ledger
/// for quick-approvable approval notifications.
///
/// Compiled into both the main app and `GOAT2NativeNotificationService` (uses only system frameworks).
public final class ApprovalAlertReceiptLedger: @unchecked Sendable {
    public static let maxReceipts = 256

    private enum Backing {
        case file(directory: URL, lockTimeout: TimeInterval)
        case memory(NSLock, Box)
    }

    private final class Box: @unchecked Sendable {
        var receipts: [ApprovalAlertReceipt] = []
    }

    private let backing: Backing

    public init(directory: URL, lockTimeout: TimeInterval = 2) {
        self.backing = .file(directory: directory, lockTimeout: lockTimeout)
    }

    public init(inMemory: Bool = true) {
        _ = inMemory
        self.backing = .memory(NSLock(), Box())
    }

    /// Persists a newly issued receipt. Returns `false` if storage cannot be locked or written;
    /// callers MUST strip quick-approve actions whenever `record` returns `false`.
    @discardableResult
    public func record(_ receipt: ApprovalAlertReceipt) -> Bool {
        guard !receipt.receiptID.isEmpty,
              !receipt.notificationIdentifier.isEmpty,
              !receipt.eventID.isEmpty,
              !receipt.environmentID.isEmpty,
              !receipt.threadID.isEmpty,
              !receipt.requestID.isEmpty,
              receipt.expiresAtMs > receipt.issuedAtMs
        else { return false }
        return mutate { receipts in
            receipts.removeAll { $0.receiptID == receipt.receiptID }
            receipts.append(receipt)
            if receipts.count > Self.maxReceipts {
                receipts.removeFirst(receipts.count - Self.maxReceipts)
            }
            return true
        } ?? false
    }

    /// Non-consuming validation of EVERY bound delivery field, single-use status, and expiry.
    /// Allows callers to reject forged/expired alerts before dialing on cold wake without burning
    /// the single-use receipt if the background dial fails or times out.
    public func validate(
        receiptID: String?,
        expectedSource: ApprovalAlertSource,
        notificationIdentifier: String,
        eventID: String?,
        environmentID: String?,
        threadID: String?,
        requestID: String,
        categoryIdentifier: String,
        shownTitle: String,
        shownSubtitle: String,
        shownBody: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> ApprovalAlertReceiptClaimResult {
        guard let receiptID, !receiptID.isEmpty else {
            return .rejected("Missing approval notification receipt.")
        }
        guard let eventID, !eventID.isEmpty else {
            return .rejected("Missing eventId for approval notification receipt.")
        }
        let outcome: ApprovalAlertReceiptClaimResult? = readOnly { receipts in
            Self.verifyReceipt(
                in: receipts,
                receiptID: receiptID,
                expectedSource: expectedSource,
                notificationIdentifier: notificationIdentifier,
                eventID: eventID,
                environmentID: environmentID,
                threadID: threadID,
                requestID: requestID,
                categoryIdentifier: categoryIdentifier,
                shownTitle: shownTitle,
                shownSubtitle: shownSubtitle,
                shownBody: shownBody,
                nowMs: nowMs
            ).result
        }
        return outcome ?? .rejected("Approval notification receipt store unavailable.")
    }

    /// Atomically verifies EVERY bound delivery field, checks single-use & expiry, and marks the
    /// receipt consumed before returning `.claimed`. Fails closed on any mismatch or storage failure.
    public func claim(
        receiptID: String?,
        expectedSource: ApprovalAlertSource,
        notificationIdentifier: String,
        eventID: String?,
        environmentID: String?,
        threadID: String?,
        requestID: String,
        categoryIdentifier: String,
        shownTitle: String,
        shownSubtitle: String,
        shownBody: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> ApprovalAlertReceiptClaimResult {
        guard let receiptID, !receiptID.isEmpty else {
            return .rejected("Missing approval notification receipt.")
        }
        guard let eventID, !eventID.isEmpty else {
            return .rejected("Missing eventId for approval notification receipt.")
        }
        let outcome: ApprovalAlertReceiptClaimResult? = mutate { receipts in
            let check = Self.verifyReceipt(
                in: receipts,
                receiptID: receiptID,
                expectedSource: expectedSource,
                notificationIdentifier: notificationIdentifier,
                eventID: eventID,
                environmentID: environmentID,
                threadID: threadID,
                requestID: requestID,
                categoryIdentifier: categoryIdentifier,
                shownTitle: shownTitle,
                shownSubtitle: shownSubtitle,
                shownBody: shownBody,
                nowMs: nowMs
            )
            if let idx = check.consumeIndex {
                receipts[idx].consumed = true
            }
            return check.result
        }
        return outcome ?? .rejected("Approval notification receipt store unavailable.")
    }

    private static func verifyReceipt(
        in receipts: [ApprovalAlertReceipt],
        receiptID: String,
        expectedSource: ApprovalAlertSource,
        notificationIdentifier: String,
        eventID: String,
        environmentID: String?,
        threadID: String?,
        requestID: String,
        categoryIdentifier: String,
        shownTitle: String,
        shownSubtitle: String,
        shownBody: String,
        nowMs: Int64
    ) -> (result: ApprovalAlertReceiptClaimResult, consumeIndex: Int?) {
        guard let idx = receipts.firstIndex(where: { $0.receiptID == receiptID }) else {
            return (.rejected("Approval notification receipt not found."), nil)
        }
        let r = receipts[idx]
        guard !r.consumed else {
            return (.rejected("Approval notification receipt already consumed."), nil)
        }
        guard r.source == expectedSource else {
            return (.rejected("Approval notification provenance mismatch."), nil)
        }
        guard r.notificationIdentifier == notificationIdentifier else {
            return (.rejected("Approval notification identifier mismatch."), nil)
        }
        guard r.eventID == eventID else {
            return (.rejected("Approval notification eventId mismatch."), nil)
        }
        if let env = environmentID, !env.isEmpty, r.environmentID != env {
            return (.rejected("Approval notification environment mismatch."), nil)
        }
        if let thr = threadID, !thr.isEmpty, r.threadID != thr {
            return (.rejected("Approval notification thread mismatch."), nil)
        }
        guard r.requestID == requestID else {
            return (.rejected("Approval notification requestId mismatch."), nil)
        }
        guard r.categoryIdentifier == categoryIdentifier else {
            return (.rejected("Approval notification category mismatch."), nil)
        }
        guard r.shownTitle == shownTitle,
              r.shownSubtitle == shownSubtitle,
              r.shownBody == shownBody else {
            return (.rejected("Approval notification content mismatch."), nil)
        }
        guard nowMs <= r.expiresAtMs else {
            return (.rejected("Approval notification expired."), idx)
        }
        return (.claimed(r), idx)
    }

    private func readOnly<T>(_ body: ([ApprovalAlertReceipt]) -> T) -> T? {
        switch backing {
        case .memory(let lock, let box):
            return lock.withLock { body(box.receipts) }
        case .file(let directory, let lockTimeout):
            return exclusively(directory: directory, lockTimeout: lockTimeout) {
                let file = directory.appendingPathComponent("approval_receipts.json")
                if FileManager.default.fileExists(atPath: file.path) {
                    guard let data = try? Data(contentsOf: file),
                          let decoded = try? JSONDecoder().decode([ApprovalAlertReceipt].self, from: data)
                    else { return nil }
                    return body(decoded)
                }
                return body([])
            }
        }
    }

    private func mutate<T>(_ body: (inout [ApprovalAlertReceipt]) -> T) -> T? {
        switch backing {
        case .memory(let lock, let box):
            return lock.withLock { body(&box.receipts) }
        case .file(let directory, let lockTimeout):
            return exclusively(directory: directory, lockTimeout: lockTimeout) {
                let file = directory.appendingPathComponent("approval_receipts.json")
                var current: [ApprovalAlertReceipt]
                if FileManager.default.fileExists(atPath: file.path) {
                    guard let data = try? Data(contentsOf: file),
                          let decoded = try? JSONDecoder().decode([ApprovalAlertReceipt].self, from: data)
                    else { return nil }
                    current = decoded
                } else {
                    current = []
                }
                let result = body(&current)
                guard let encoded = try? JSONEncoder().encode(current) else { return nil }
                do {
                    #if os(iOS)
                    try encoded.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
                    #else
                    try encoded.write(to: file, options: .atomic)
                    #endif
                    return result
                } catch {
                    return nil
                }
            }
        }
    }

    private func exclusively<T>(directory: URL, lockTimeout: TimeInterval, _ body: () -> T?) -> T? {
        var folder = directory
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
        let fd = open(directory.appendingPathComponent("approval_receipts.lock").path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        let deadline = Date().addingTimeInterval(lockTimeout)
        while flock(fd, LOCK_EX | LOCK_NB) != 0 {
            guard errno == EWOULDBLOCK || errno == EINTR, Date() < deadline else { return nil }
            usleep(10_000)
        }
        defer { flock(fd, LOCK_UN) }
        return body()
    }
}
