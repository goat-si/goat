import Foundation
import Observation

/// Keys the person added in a composer. They live in memory only: no draft, UserDefaults, database or log ever sees them.
///
/// A key belongs to the composer until its message is dispatched. Then it is ready for a request the agent opens afterwards.
@MainActor
@Observable
final class PendingComposerSecretsStore {
    static let shared = PendingComposerSecretsStore()

    struct Ready: Identifiable, Sendable, Equatable {
        let id: UUID
        let name: String
        /// Requests that were already open at the dispatch. The key was not meant for them.
        let earlierRequestIDs: Set<String>
    }

    private(set) var chips: [String: [PendingComposerSecretChip]] = [:]
    private(set) var ready: [String: [Ready]] = [:]
    @ObservationIgnored private var values: [UUID: SecretBytes] = [:]
    @ObservationIgnored private let retention: SecretRetention

    init(retention: SecretRetention? = nil) {
        self.retention = retention ?? SecretRetention()
        self.retention.onExpire = { [weak self] scope in self?.clear(scope) }
    }

    func chips(in scope: String) -> [PendingComposerSecretChip] { chips[scope] ?? [] }

    func hasValueChips(in scope: String) -> Bool { chips(in: scope).contains { $0.source == .value } }

    @discardableResult
    func add(name: String, value: String, to scope: String) -> PendingComposerSecretChip {
        let chip = PendingComposerSecretChip(name: uniqueName(name, in: scope), source: .value)
        values[chip.id] = SecretBytes(value)
        chips[scope, default: []].append(chip)
        return chip
    }

    @discardableResult
    func add(name: String, reference: String, to scope: String) -> PendingComposerSecretChip {
        let chip = PendingComposerSecretChip(name: uniqueName(name, in: scope), source: .reference(reference))
        chips[scope, default: []].append(chip)
        return chip
    }

    func remove(_ id: UUID, from scope: String) {
        values[id] = nil
        chips[scope]?.removeAll { $0.id == id }
        ready[scope]?.removeAll { $0.id == id }
    }

    /// Takes a key out of the composer again, for "Paste as text".
    func takeValue(_ id: UUID, from scope: String) -> String? {
        defer { remove(id, from: scope) }
        return values[id]?.text
    }

    /// The host confirmed the message that named these chips.
    func markDispatched(_ ids: Set<UUID>, in scope: String, openRequestIDs: Set<String>) {
        let sent = chips(in: scope).filter { ids.contains($0.id) }
        chips[scope]?.removeAll { ids.contains($0.id) }
        ready[scope, default: []] += sent.filter { $0.source == .value }.map {
            Ready(id: $0.id, name: $0.name, earlierRequestIDs: openRequestIDs)
        }
    }

    /// Keys a request may use: single-value requests only, opened after the message went out.
    func readySecrets(in scope: String, requestID: String, kind: SecretFieldKind) -> [Ready] {
        guard kind == .value else { return [] }
        return (ready[scope] ?? []).filter { !$0.earlierRequestIDs.contains(requestID) }
    }

    func readyValue(_ id: UUID) -> String? { values[id]?.text }

    func enter(_ scope: String) { retention.enter(scope) }
    func leave(_ scope: String) { retention.leave(scope) }
    func expireIfDue(_ scope: String) { retention.expireIfDue(scope) }

    func clear(_ scope: String) {
        let ids = chips(in: scope).map(\.id) + (ready[scope] ?? []).map(\.id)
        ids.forEach { values[$0] = nil }
        chips[scope] = nil
        ready[scope] = nil
    }

    private func uniqueName(_ name: String, in scope: String) -> String {
        let used = Set(chips(in: scope).map(\.name) + (ready[scope] ?? []).map(\.name))
        guard used.contains(name) else { return name }
        // 64 characters is the longest name that every client reads.
        return (2...).lazy.map { "_\($0)" }.map { String(name.prefix(64 - $0.count)) + $0 }.first { !used.contains($0) } ?? name
    }
}

/// What the person typed into a request. A form is kept while they fetch a password from another app.
struct SecretRequestForm: Equatable, CustomStringConvertible, CustomReflectable {
    var value = ""
    var username = ""
    var setupKey = ""
    var card: [String: String] = [:]
    /// The saved card to use. Only its security code is typed then.
    var savedCard: VaultChoiceItem?
    /// New with every pick, so that the same card picked again is not the earlier pick.
    var pickID: UUID?
    /// The composer key the value came from. It is dropped once it was used.
    var readyID: UUID?
    /// The 1Password account a typed op:// reference is read from, when there are several.
    var accountID: String?

    var description: String { "<redacted>" }
    var customMirror: Mirror { Mirror(self, children: [:]) }

    /// The code of one card must not go out with another one.
    mutating func pickCard(_ picked: VaultChoiceItem?) {
        guard picked != savedCard else { return }
        card = [:]
        savedCard = picked
        pickID = UUID()
    }
}

@MainActor
@Observable
final class SecretRequestDraftStore {
    static let shared = SecretRequestDraftStore()

    private var forms: [String: [String: SecretRequestForm]] = [:]
    @ObservationIgnored private let retention: SecretRetention

    init(retention: SecretRetention? = nil) {
        self.retention = retention ?? SecretRetention()
        self.retention.onExpire = { [weak self] scope in self?.forms[scope] = nil }
    }

    func form(scope: String, requestID: String) -> SecretRequestForm { forms[scope]?[requestID] ?? SecretRequestForm() }

    func setForm(_ form: SecretRequestForm, scope: String, requestID: String) { forms[scope, default: [:]][requestID] = form }

    func clear(scope: String, requestID: String) { forms[scope]?[requestID] = nil }

    /// Drops the forms of requests that closed.
    func keepOnly(_ requestIDs: Set<String>, in scope: String) {
        guard let current = forms[scope], !Set(current.keys).isSubset(of: requestIDs) else { return }
        forms[scope] = current.filter { requestIDs.contains($0.key) }
    }

    func enter(_ scope: String) { retention.enter(scope) }
    func leave(_ scope: String) { retention.leave(scope) }
    func expireIfDue(_ scope: String) { retention.expireIfDue(scope) }
}
