import Foundation
import Observation

/// Holds a message back until the person agreed to the AI provider that gets it (App Review 5.1.2(i)). A composer is a scope, the same
/// one ComposerSecretState uses, and the composer's SecretTextWarning shows the question.
@MainActor
@Observable
public final class AIDataConsentGate {
    public static let shared = AIDataConsentGate()

    struct Question: Identifiable, Equatable {
        let id = UUID()
        let recipient: AIDataRecipient
    }

    private(set) var questions: [String: Question] = [:]
    @ObservationIgnored private var waiting: [String: [@MainActor (Bool) -> Void]] = [:]
    @ObservationIgnored var store: AIDataConsentStore
    /// The app turns this on when it starts. Unit tests and previews that build a screen on its own send at once.
    @ObservationIgnored var isRequired: Bool
    /// Demo Mode sends nothing to anyone. An agreement given there would also count for a real computer with the id of a sample one.
    @ObservationIgnored var showsSampleData: @MainActor () -> Bool = { DemoModeController.shared.phase == .active }

    init(store: AIDataConsentStore = .shared, isRequired: Bool = false) {
        self.store = store
        self.isRequired = isRequired
    }

    public func requireConsent() { isRequired = true }

    func question(in scope: String) -> Question? { questions[scope] }

    /// A notification cannot ask, so its reply goes out only to a provider that is known and that the person agreed to before.
    func allowsWithoutAsking(_ recipient: AIDataRecipient?) -> Bool {
        guard isRequired else { return true }
        guard let recipient, !recipient.providers.isEmpty else { return false }
        return store.covers(recipient)
    }

    /// True when the message may go now. Otherwise the question opens, and Agree runs resume.
    func allows(_ recipient: AIDataRecipient, in scope: String, resume: @escaping @MainActor () -> Void) -> Bool {
        guard needsQuestion(recipient) else { return true }
        // A second tap while the question is open adds nothing.
        if !recipient.isSame(as: questions[scope]?.recipient) { ask(recipient, in: scope) { if $0 { resume() } } }
        return false
    }

    /// Returns once the person answered. A second message of the same scope is not sent, and files (joins) share one question.
    func confirm(_ recipient: AIDataRecipient, in scope: String, joins: Bool = false) async -> Bool {
        guard needsQuestion(recipient) else { return true }
        if recipient.isSame(as: questions[scope]?.recipient), !joins { return false }
        return await withCheckedContinuation { answer in ask(recipient, in: scope) { answer.resume(returning: $0) } }
    }

    func answer(_ scope: String, agrees: Bool) {
        guard let question = questions.removeValue(forKey: scope) else { return }
        if agrees { store.agree(to: question.recipient) }
        for reply in waiting.removeValue(forKey: scope) ?? [] { reply(agrees) }
    }

    var asks: Bool { isRequired && !showsSampleData() }

    func needsQuestion(_ recipient: AIDataRecipient) -> Bool { asks && !store.covers(recipient) }

    private func ask(_ recipient: AIDataRecipient, in scope: String, reply: @escaping @MainActor (Bool) -> Void) {
        if !recipient.isSame(as: questions[scope]?.recipient) {
            // Another provider was picked meanwhile. An answer about the first one says nothing about this one.
            answer(scope, agrees: false)
            questions[scope] = Question(recipient: recipient)
        }
        waiting[scope, default: []].append(reply)
    }
}
