import Foundation

@MainActor
final class GoatBotDraftState {
    fileprivate var store: ComposerDraftStore?
    fileprivate var observation: GoatBotDraftObservation?
    /// The box changes because of what is stored, so there is nothing to save.
    fileprivate var isShowingStored = false
}

/// Unsent words of a bot chat. They are kept in the composer's draft file under the bot and the chat, so they are still there
/// after another tab, another chat or a restart. Photos are not kept: a chat deletes its staged files when it is left.
extension GoatBotFullViewModel {
    /// Where the words are kept. Nil keeps them only as long as the chat is open. The route hands over the app's store.
    var draftStore: ComposerDraftStore? {
        get { draftState.store }
        set {
            draftState.store = newValue
            draftState.observation = newValue.map { store in
                GoatBotDraftObservation(store: store) { [weak self] in self?.draftWasRead(key: $0) }
            }
            if composerText.isEmpty { showStoredDraft() }
        }
    }

    /// Nil without a chat. The raw ids keep this key apart from that of the same chat opened as a thread.
    var draftKey: String? {
        guard let bot, let chatID, !chatID.isEmpty else { return nil }
        let raw = [bot.id, chatID].map(HostScopedThreadID.rawThreadID(from:)).joined(separator: ":")
        return ComposerDraftStore.key(environmentID: outboxEnvironmentID, threadID: "bot-chat:\(raw)")
    }

    /// The queued message being changed is not a draft. The draft from before it stays stored meanwhile.
    func saveDraft() {
        guard !draftState.isShowingStored, queuedEdit == nil, let draftStore, let draftKey else { return }
        draftStore.setDraft(storableDraft, attachments: [], for: draftKey)
    }

    /// The draft as text alone. Its recipient goes in front, the way a person types it, and Send reads it from there. A form that
    /// would reach another bot is not kept, and without one the draft is not kept either.
    private var storableDraft: String {
        guard let target = addressedBotTarget, !composerText.isEmpty else { return composerText }
        let id = HostScopedThreadID.rawThreadID(from: target.botID), sources = resolvedTriggerSources
        let forms = [formatGoatBotAtHandle(name: target.name, fallbackID: id), id].map { "@\($0), \(composerText)" }
        return forms.first { form in
            guard case .bot(let read, _) = readTypedBotAddress(
                text: form, bots: sources.bots, currentBotID: bot?.id ?? "", machines: sources.machines
            ) else { return false }
            return HostScopedThreadID.rawThreadID(from: read.botID) == id
        } ?? ""
    }

    /// Puts the stored words into the box, or empties it. The recipient of the draft is part of the words now.
    func showStoredDraft() {
        draftState.isShowingStored = true
        defer { draftState.isShowingStored = false }
        clearAddressedBotTarget()
        composerText = draftKey.flatMap { draftStore?.draft(for: $0)?.text } ?? ""
    }

    /// Ends the change of a queued message: the draft from before it comes back, with `words` that are still to be sent below it.
    func finishQueuedEdit(keeping words: String = "") {
        queuedEdit = nil
        showStoredDraft()
        guard !words.isEmpty else { return }
        composerText = [composerText, words].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    /// The store reads its file in the background. The chat can be open by then.
    func draftWasRead(key: String) {
        guard key == draftKey, composerText.isEmpty, attachments.isEmpty, queuedEdit == nil else { return }
        showStoredDraft()
    }
}

/// Tells the chat which drafts the store has read from its file.
final class GoatBotDraftObservation: Sendable {
    private nonisolated(unsafe) let token: any NSObjectProtocol
    private let center: NotificationCenter

    init(store: ComposerDraftStore, onRead: @escaping @MainActor @Sendable (String) -> Void) {
        center = store.notificationCenter
        token = center.addObserver(forName: ComposerDraftStore.draftDidChangeNotification, object: store, queue: nil) { note in
            guard note.userInfo?[ComposerDraftStore.draftHydratedUserInfoKey] as? Bool == true,
                  let key = note.userInfo?[ComposerDraftStore.draftKeyUserInfoKey] as? String else { return }
            Task { @MainActor in onRead(key) }
        }
    }

    deinit { center.removeObserver(token) }
}
