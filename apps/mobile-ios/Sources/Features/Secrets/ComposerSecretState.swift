import Foundation
import Observation

/// What the composer of one thread asks the person about keys. In memory only.
@MainActor
@Observable
final class ComposerSecretState {
    static let shared = ComposerSecretState()

    enum Warning: Sendable, Equatable {
        /// First step: keep the key private, or go on.
        case found
        /// Second step: really send it as text.
        case confirm
    }

    private(set) var warnings: [String: Warning] = [:]
    var addSheetScope: String?
    /// The request whose sheet should open, after a paste filled its form.
    var requestedSheet: String?
    /// The exact text the person agreed to send. Any edit asks again.
    @ObservationIgnored private var approved: [String: SecretBytes] = [:]

    func warning(in scope: String) -> Warning? { warnings[scope] }
    func warn(_ scope: String) { warnings[scope] = .found }
    func askAgain(_ scope: String) { warnings[scope] = .confirm }
    func dismissWarning(_ scope: String) { warnings[scope] = nil }

    func approve(_ text: String, in scope: String) {
        approved[scope] = SecretBytes(text)
        warnings[scope] = nil
    }

    /// True when the text holds no key, or the person agreed to send exactly this text. Otherwise the warning opens.
    func allowsText(_ text: String, in scope: String) -> Bool {
        guard ComposerSecretScanner.containsSecret(text), !takeApproval(for: text, in: scope) else { return true }
        warn(scope)
        return false
    }

    /// Uses the approval up.
    func takeApproval(for text: String, in scope: String) -> Bool { approved.removeValue(forKey: scope)?.text == text }
}
