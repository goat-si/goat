import Foundation

@MainActor
final class GoatBotDraftState {
    fileprivate var store: ComposerDraftStore?
    fileprivate var observation: GoatBotDraftObservation?
    /// The box changes because of what is stored, so there is nothing to save.
    fileprivate var isShowingStored = false
    /// The box and the stored words when they last agreed. Other stored words come from another screen of the same chat.
    fileprivate var agreed = (box: "", stored: "")
    /// The same for the quote. The stored one can differ, because the drafts file never holds a key.
    fileprivate var agreedQuote: (box: GoatQuotedMessage?, stored: GoatQuotedMessage?)
}

/// Unsent words of a bot chat. They are kept in the composer's draft file under the bot and the chat, so they are still there
/// after another tab, another chat or a restart. Photos stay with their chat until the app ends (GoatBotUnsentFiles.swift).
extension GoatBotFullViewModel {
    /// Where the words are kept. Nil keeps them only as long as the chat is open. The route hands over the app's store.
    var draftStore: ComposerDraftStore? {
        get { draftState.store }
        set {
            draftState.store = newValue
            draftState.observation = newValue.map { store in
                GoatBotDraftObservation(store: store) { [weak self] key, isRead in
                    if isRead { self?.draftWasRead(key: key) } else { self?.draftWasChanged(key: key) }
                }
            }
            if composerText.isEmpty, composerQuote == nil { showStoredDraft() }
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
        let before = storedWords, quoteBefore = storedQuote
        draftStore.setDraft(storableDraft, attachments: [], quote: .some(composerQuote), for: draftKey)
        draftState.agreed = (composerText, storedWords)
        draftState.agreedQuote = (composerQuote, storedQuote)
        if storedWords != before || storedQuote != quoteBefore { draftStore.postDraftChange(for: draftKey) }
    }

    private var storedWords: String { draftKey.flatMap { draftStore?.draft(for: $0)?.text } ?? "" }
    private var storedQuote: GoatQuotedMessage? { draftKey.flatMap { draftStore?.draft(for: $0)?.quote } }

    /// The draft as text alone. Its recipient goes in front, the way a person types it, and Send reads it from there. A form that
    /// would reach another bot is not kept. When the bot has left the list, Send refuses the name, and the words stay.
    private var storableDraft: String {
        guard let target = addressedBotTarget, !composerText.isEmpty else { return composerText }
        let id = HostScopedThreadID.rawThreadID(from: target.botID), sources = resolvedTriggerSources
        let forms = [formatGoatBotAtHandle(name: target.name, fallbackID: id), id].map { "@\($0), \(composerText)" }
        let reads = forms.map { readTypedBotAddress(text: $0, bots: sources.bots, currentBotID: bot?.id ?? "", machines: sources.machines) }
        let known = reads.firstIndex { read in
            if case .bot(let target, _) = read { HostScopedThreadID.rawThreadID(from: target.botID) == id } else { false }
        }
        let unknown = reads.firstIndex { if case .unknown = $0 { true } else { false } }
        return (known ?? unknown).map { forms[$0] } ?? ""
    }

    /// Puts the stored words into the box, or empties it. The recipient of the draft is part of the words now.
    func showStoredDraft() {
        draftState.isShowingStored = true
        defer { draftState.isShowingStored = false }
        clearAddressedBotTarget()
        composerText = storedWords
        composerQuote = storedQuote
        draftState.agreed = (composerText, composerText)
        draftState.agreedQuote = (composerQuote, composerQuote)
    }

    /// Ends the change of a queued message: the draft from before it comes back, with `words` that are still to be sent below it.
    /// A draft for another bot goes below the words instead, or its address would take them along to that bot.
    func finishQueuedEdit(keeping words: String = "") {
        queuedEdit = nil
        showStoredDraft()
        guard !words.isEmpty else { return }
        let sources = resolvedTriggerSources
        let isAddressed = readTypedBotAddress(
            text: composerText, bots: sources.bots, currentBotID: bot?.id ?? "", machines: sources.machines
        ) != .none
        composerText = (isAddressed ? [words, composerText] : [composerText, words]).filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    /// The store reads its file in the background. The chat can be open by then.
    func draftWasRead(key: String) {
        guard key == draftKey, composerText.isEmpty, composerQuote == nil, attachments.isEmpty, queuedEdit == nil else { return }
        showStoredDraft()
    }

    /// The same chat can be open twice, deeper in the navigation or in another window. A box that nobody typed in since then
    /// follows, so sent words are not offered again.
    private func draftWasChanged(key: String) {
        guard key == draftKey, queuedEdit == nil,
              storedWords != draftState.agreed.stored || storedQuote != draftState.agreedQuote.stored,
              composerText == draftState.agreed.box, composerQuote == draftState.agreedQuote.box else { return }
        showStoredDraft()
    }
}

/// Tells the chat which drafts the store has read from its file, and which ones changed.
final class GoatBotDraftObservation: Sendable {
    private nonisolated(unsafe) let token: any NSObjectProtocol
    private let center: NotificationCenter

    init(store: ComposerDraftStore, onChange: @escaping @MainActor @Sendable (_ key: String, _ isRead: Bool) -> Void) {
        center = store.notificationCenter
        token = center.addObserver(forName: ComposerDraftStore.draftDidChangeNotification, object: store, queue: nil) { note in
            guard let key = note.userInfo?[ComposerDraftStore.draftKeyUserInfoKey] as? String else { return }
            let isRead = note.userInfo?[ComposerDraftStore.draftHydratedUserInfoKey] as? Bool == true
            Task { @MainActor in onChange(key, isRead) }
        }
    }

    deinit { center.removeObserver(token) }
}
