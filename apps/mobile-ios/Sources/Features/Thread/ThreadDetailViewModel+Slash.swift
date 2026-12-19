import Foundation

/// Composer `/` suggestions from `ComposerSlashCommandCatalog` (TICKET-09). `@` and `$` sources belong to lane 12B,
/// so a mention token lists nothing here (no fixture rows ship).
extension ThreadDetailViewModel {
    /// Active `@mention` or `/slash` token at the end of the composer draft. A `/` word triggers anywhere (RN
    /// `/model` and `/status` work mid-message), but a query holding another `/` is a file path and never does
    /// (Audit-N2 P2-3).
    public var activeAutocompleteToken: (trigger: ComposerAutocompleteTrigger, query: String)? {
        guard let last = draftText.last, !last.isWhitespace else { return nil }
        var start = draftText.endIndex
        while start > draftText.startIndex {
            let previous = draftText.index(before: start)
            if draftText[previous].isWhitespace { break }
            start = previous
        }
        let lastWord = draftText[start...]
        if lastWord.hasPrefix("@") {
            return (.mention, String(lastWord.dropFirst()))
        }
        if lastWord.hasPrefix("/") {
            let query = String(lastWord.dropFirst())
            if !query.contains("/") { return (.slash, query) }
        }
        return nil
    }

    public var attachmentCapabilities: ComposerAttachmentCapabilities {
        if case .loaded(let detail) = loadState { return detail.attachmentCapabilities }
        return ComposerAttachmentCapabilities()
    }

    /// Catalog gates this view model knows; destinations outside the composer are passed in by the bar.
    public func slashContext(canOpenStatus: Bool, canOpenBoard: Bool, offersFork: Bool, canClear: Bool) -> ComposerSlashContext {
        var context = ComposerSlashContext()
        context.hasThread = true
        context.canOpenStatus = canOpenStatus
        context.canOpenBoard = canOpenBoard
        context.offersFork = offersFork
        context.sideChatAllowed = sideChatAllowed
        context.canClear = canClear
        context.atMessageStart = activeSlashTokenStartsMessage
        context.hasCompactableConversation = !messages.isEmpty
        if case .loaded(let detail) = loadState {
            context.providerCommands = detail.providerSlashCommands
        }
        return context
    }

    /// The `/` token is the first thing in the draft (RN `trigger.rangeStart === 0`).
    var activeSlashTokenStartsMessage: Bool {
        guard let token = activeAutocompleteToken, token.trigger == .slash else { return false }
        let trimmed = draftText.drop(while: { $0.isWhitespace })
        return trimmed.count == token.query.count + 1
    }

    public func slashSuggestions(_ context: ComposerSlashContext) -> [ComposerSlashCommand] {
        guard let token = activeAutocompleteToken, token.trigger == .slash else { return [] }
        return ComposerSlashCommandCatalog.matches(context, query: token.query)
    }

    /// Suggestions with no outside destinations wired (only `/model`, message-start and provider rows).
    public var autocompleteSuggestions: [ComposerAutocompleteItem] {
        slashSuggestions(slashContext(canOpenStatus: false, canOpenBoard: false, offersFork: false, canClear: false))
            .map(Self.autocompleteItem(for:))
    }

    static func autocompleteItem(for command: ComposerSlashCommand) -> ComposerAutocompleteItem {
        let insertText: String
        if case .insert(let text) = command.action { insertText = text } else { insertText = "" }
        return ComposerAutocompleteItem(
            id: "slash:\(command.name)",
            trigger: .slash,
            insertText: insertText,
            title: command.label,
            subtitle: command.description,
            sfSymbol: "terminal"
        )
    }

    /// Replaces the active `/` token with `replacement` (empty clears it).
    public func replaceActiveSlashToken(with replacement: String) {
        if let range = draftText.range(of: "/", options: .backwards) {
            draftText.replaceSubrange(range.lowerBound..<draftText.endIndex, with: replacement)
        }
    }

    /// Runs the built-in parts of a picked command; returns the action for destinations the bar owns.
    @discardableResult
    public func applySlashCommand(_ command: ComposerSlashCommand) -> ComposerSlashCommand.Action? {
        switch command.action {
        case .insert(let text):
            replaceActiveSlashToken(with: text)
            return nil
        case .openModelPicker:
            replaceActiveSlashToken(with: "")
            isModelPickerPresented = true
            return nil
        case .setInteractionMode(let mode):
            replaceActiveSlashToken(with: "")
            var next = composerConfig
            next.interactionMode = mode
            Task { await updateComposerConfiguration(next) }
            return nil
        case .openStatus, .openBoard, .fork, .clear:
            replaceActiveSlashToken(with: "")
            return command.action
        }
    }

    public func applyAutocompleteItem(_ item: ComposerAutocompleteItem) {
        let name = String(item.id.dropFirst("slash:".count))
        let context = slashContext(canOpenStatus: false, canOpenBoard: false, offersFork: false, canClear: false)
        if let command = ComposerSlashCommandCatalog.commands(context).first(where: { $0.name == name }) {
            applySlashCommand(command)
        }
    }
}
