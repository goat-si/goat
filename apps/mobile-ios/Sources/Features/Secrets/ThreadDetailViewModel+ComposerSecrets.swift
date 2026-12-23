import Foundation

/// Keys in this thread's composer. Every way a draft leaves the phone goes through `preparedSecretText`.
@MainActor
extension ThreadDetailViewModel {
    var secretStore: PendingComposerSecretsStore { .shared }

    var rewindSecretScope: String { "\(draftKey)|rewind" }

    /// A queued message as the composer shows it. Its tokens are chips.
    func queuedEditText(_ text: String) -> String { ThreadUserMessageText.draft(SentSecretReferences.split(text).body) }

    static var chipsNeedMessage: String {
        SecretVaultL10n.pick("비공개 키는 일반 메시지에만 붙일 수 있어요. 키를 빼거나 따로 보내 주세요.",
                             "A private key can only go with a normal message. Remove it, or send it separately.")
    }

    static var keyNeedsConnection: String {
        SecretVaultL10n.pick("컴퓨터가 오프라인이라 비공개 키가 든 메시지는 보내지 않았어요. 연결된 뒤 다시 보내 주세요.",
                             "The computer is offline, so a message with a private key was not sent. Send it again once connected.")
    }

    /// While a queued message is edited, the chips are the ones it was queued with.
    var composerSecretChips: [PendingComposerSecretChip] {
        editingQueuedEntry == nil ? secretStore.chips(in: draftKey) : []
    }

    /// The text to send, or nil when the person has to decide something first.
    /// It is the draft plus one placeholder per chip. A key never becomes part of it unless the person agreed to exactly this text.
    func preparedSecretText(_ rawDraft: String) -> String? {
        let text = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ComposerSecretState.shared.allowsText(text, in: draftKey) else { return nil }
        if let entry = editingQueuedEntry {
            return SentSecretReferences.joined(text, trailing: SentSecretReferences.references(in: entry.text, missingFrom: text))
        }
        let chips = secretStore.chips(in: draftKey)
        guard !chips.isEmpty else { return text }
        if isMachineOffline, secretStore.hasValueChips(in: draftKey) {
            sendErrorMessage = Self.keyNeedsConnection
            return nil
        }
        return SentSecretReferences.joined(text, trailing: chips.map(\.messageToken).joined(separator: " "))
    }

    /// Chips that the message being sent names. Chips added later stay in the composer.
    var outgoingSecretIDs: Set<UUID> { Set(composerSecretChips.map(\.id)) }

    /// The host has the message. Its keys may now answer a request that opens from here on, or since `openBefore` when that the
    /// host has it was learned late.
    func secretsDispatched(_ ids: Set<UUID>, openBefore: Set<String>? = nil) {
        guard !ids.isEmpty else { return }
        secretStore.markDispatched(ids, in: draftKey, openRequestIDs: openBefore ?? openSecretRequestIDs)
    }

    /// The message waits on this phone. A key cannot wait with it, so the key is dropped and the person is told.
    func secretsHeldBack(_ ids: Set<UUID>) {
        let chips = secretStore.chips(in: draftKey).filter { ids.contains($0.id) }
        chips.forEach { secretStore.remove($0.id, from: draftKey) }
        guard chips.contains(where: { $0.source == .value }) else { return }
        sendErrorMessage = SecretVaultL10n.pick(
            "메시지가 전송을 기다리고 있어요. 비공개 키는 이 폰에서 지웠으니 에이전트가 요청하면 다시 입력해 주세요.",
            "The message is waiting to be sent. The private key was removed from this phone, so enter it when the agent asks."
        )
    }

    /// True when a failed send must come back to the composer instead of the outbox.
    func keepsSecretsOutOfOutbox(_ ids: Set<UUID>) -> Bool {
        secretStore.chips(in: draftKey).contains { ids.contains($0.id) && $0.source == .value }
    }

    // MARK: - Paste

    /// Handles a paste that contains a key. Nil leaves the paste to the composer.
    func handlePastedSecret(_ text: String) -> ComposerPasteHandling? {
        guard editingQueuedEntry == nil else { return nil }
        let matches = ComposerSecretScanner.matches(in: text)
        guard !matches.isEmpty else { return nil }
        // A paste that was only the key leaves nothing to type.
        let onlyKey = matches.count == 1 && text.trimmingCharacters(in: .whitespacesAndNewlines) == String(text[matches[0].range])
        if onlyKey, let match = matches.first, let request = pasteTargetRequest,
           SecretRequestDraftStore.shared.form(scope: draftKey, requestID: request).value.isEmpty {
            var form = SecretRequestDraftStore.shared.form(scope: draftKey, requestID: request)
            form.value = String(text[match.range])
            SecretRequestDraftStore.shared.setForm(form, scope: draftKey, requestID: request)
            ComposerSecretState.shared.requestedSheet = secretRouteKey(request)
            return .attached
        }
        let clean = keepPrivate(text, matches: matches)
        return onlyKey ? .attached : .replace(clean)
    }

    /// The one open request that takes a single value over a usable connection.
    private var pasteTargetRequest: String? {
        let open = ThreadPendingRequests.secretRequests(in: messages).filter(\.canRespond)
        guard open.count == 1, let card = open.first, card.fieldKind == .value,
              let route = SecretRouteStore.shared.state(secretRouteKey(card.decisionID)), !route.locksInput else { return nil }
        return card.decisionID
    }

    @discardableResult
    private func keepPrivate(_ text: String, matches: [ComposerSecretScanner.Match]) -> String {
        ComposerSecretScanner.replacingSecrets(in: text) { match in
            secretStore.add(name: match.suggestedName, value: String(text[match.range]), to: draftKey).name
        }
    }

    // MARK: - Typed keys

    /// "Keep private": the typed key becomes a chip, and the text keeps its name. A queued message cannot wait with a key.
    func keepTypedSecretsPrivate() {
        ComposerSecretState.shared.dismissWarning(draftKey)
        guard editingQueuedEntry == nil else {
            draftText = ComposerSecretScanner.replacingSecrets(in: draftText) { $0.suggestedName }
            return
        }
        draftText = keepPrivate(draftText, matches: ComposerSecretScanner.matches(in: draftText))
    }

    func approveTypedSecrets() {
        ComposerSecretState.shared.approve(draftText.trimmingCharacters(in: .whitespacesAndNewlines), in: draftKey)
    }

    func enterSecretScope() {
        secretStore.enter(draftKey)
        SecretRequestDraftStore.shared.enter(draftKey)
    }

    func leaveSecretScope() {
        secretStore.leave(draftKey)
        SecretRequestDraftStore.shared.leave(draftKey)
    }
}
