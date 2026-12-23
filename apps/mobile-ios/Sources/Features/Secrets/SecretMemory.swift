import CryptoKit
import Foundation

/// Bytes of one secret. They are overwritten when dropped, and printing the box shows nothing.
final class SecretBytes: @unchecked Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    private var bytes: [UInt8]

    init(_ text: String) { bytes = Array(text.utf8) }

    deinit { for index in bytes.indices { bytes[index] = 0 } }

    /// A short-lived copy for a form field or one request.
    var text: String { String(decoding: bytes, as: UTF8.self) }
    var description: String { "<redacted>" }
    var debugDescription: String { "<redacted>" }
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Tells whether two values are the same without keeping either. The key is new in every run of the app.
struct SecretFingerprint: Sendable, Equatable {
    private static let key = SymmetricKey(size: .bits256)
    private let code: Data

    init(_ value: SecretBytes) { code = Data(HMAC<SHA256>.authenticationCode(for: Data(value.text.utf8), using: Self.key)) }
}

/// Decides when memory-only values of a thread are dropped: 2 minutes after the person leaves it or the app.
@MainActor
final class SecretRetention {
    static let limit: Duration = .seconds(120)

    private let now: () -> ContinuousClock.Instant
    private var leftAt: [String: ContinuousClock.Instant] = [:]
    private var timers: [String: Task<Void, Never>] = [:]
    var onExpire: (String) -> Void = { _ in }

    init(now: @escaping () -> ContinuousClock.Instant = { ContinuousClock.now }) { self.now = now }

    func leave(_ scope: String) {
        guard leftAt[scope] == nil else { return }
        leftAt[scope] = now()
        timers[scope] = Task { [weak self] in
            try? await Task.sleep(for: Self.limit, clock: .continuous)
            if !Task.isCancelled { self?.expireIfDue(scope) }
        }
    }

    /// Back in the thread: keeps the values if the person was away for less than the limit.
    func enter(_ scope: String) {
        expireIfDue(scope)
        leftAt[scope] = nil
        timers.removeValue(forKey: scope)?.cancel()
    }

    func expireIfDue(_ scope: String) {
        guard let left = leftAt[scope], left.duration(to: now()) >= Self.limit else { return }
        leftAt[scope] = nil
        timers.removeValue(forKey: scope)?.cancel()
        onExpire(scope)
    }
}
