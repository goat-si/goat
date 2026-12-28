import Foundation

/// Composer `/` suggestions from `ComposerSlashCommandCatalog` (TICKET-09). `@` and `$` sources belong to lane 12B,
/// so a mention token lists nothing here (no fixture rows ship).
extension ThreadDetailViewModel {
    /// Active `/` trigger at `cursorUTF16` (or the end of `composerText` when omitted), using the shared UTF-16
    /// trigger engine instead of scanning from `composerText.last`.
    public func slashTrigger(cursorUTF16: Int? = nil) -> ComposerTrigger? {
        let cursor = cursorUTF16 ?? (composerText as NSString).length
        guard let trigger = detectComposerTrigger(text: composerTriggerText, cursorUTF16: cursor),
              trigger.kind == .slashCommand else { return nil }
        return trigger
    }

    /// Active `@mention` or `/slash` token at the end of the composer draft.
    public var activeAutocompleteToken: (trigger: ComposerAutocompleteTrigger, query: String)? {
        let cursor = (composerText as NSString).length
        guard let trigger = detectComposerTrigger(text: composerTriggerText, cursorUTF16: cursor) else { return nil }
        switch trigger.kind {
        case .path:
            return (.mention, trigger.query)
        case .slashCommand:
            return (.slash, trigger.query)
        default:
            return nil
        }
    }

    public var attachmentCapabilities: ComposerAttachmentCapabilities {
        if case .loaded(let detail) = loadState { return detail.attachmentCapabilities }
        return ComposerAttachmentCapabilities()
    }

    /// Catalog gates this view model knows; destinations outside the composer are passed in by the bar.
    public func slashContext(
        canOpenStatus: Bool,
        canOpenBoard: Bool,
        offersFork: Bool,
        canClear: Bool,
        cursorUTF16: Int? = nil,
        skills: [ComposerSkillEntry] = []
    ) -> ComposerSlashContext {
        var context = ComposerSlashContext()
        context.hasThread = true
        context.canOpenStatus = canOpenStatus
        context.canOpenBoard = canOpenBoard
        context.offersFork = offersFork
        context.reservesFork = true
        context.sideChatAllowed = sideChatAllowed
        context.canClear = canClear
        context.atMessageStart = slashTrigger(cursorUTF16: cursorUTF16)?.rangeStart == 0
        context.hasCompactableConversation = !messages.isEmpty
        context.skills = skills

        let envID = resolvedComposerEnvironmentID
        let cwd = resolvedWorkspaceRoot
        let providerInstanceID = composerConfig.providerInstanceID
        let driver = resolvedThreadProviderDriver
        context.place = ComposerMentionPicks.shared.place(driver: driver)
        let resolvedModel = ComposerModelOption.resolve(
            in: availableModels,
            modelID: composerConfig.modelID,
            providerInstanceID: providerInstanceID,
            fallbackProviderID: driver
        )
        let catalogClient = client as? any GoatCoreComposerCatalogProviding
        let catalogOffersPlan = catalogClient?.cachedProviderOffersPlan(
            environmentID: envID,
            providerInstanceID: providerInstanceID,
            driver: driver
        ) ?? false
        context.providerOffersPlan = (resolvedModel?.showsInteractionModeToggle ?? false) || catalogOffersPlan

        var mergedProviderCommands: [ComposerProviderSlashCommand] = []
        var seenNames = Set<String>()
        if let catalogCommands = catalogClient?.cachedProviderSlashCommands(
            environmentID: envID,
            providerInstanceID: providerInstanceID,
            driver: driver,
            cwd: cwd
        ) {
            for command in catalogCommands {
                if seenNames.insert(command.name.lowercased()).inserted {
                    mergedProviderCommands.append(command)
                }
            }
        }
        if case .loaded(let detail) = loadState {
            for command in detail.providerSlashCommands {
                if seenNames.insert(command.name.lowercased()).inserted {
                    mergedProviderCommands.append(command)
                }
            }
        }
        context.providerCommands = mergedProviderCommands
        return context
    }

    public func slashSuggestions(_ context: ComposerSlashContext, cursorUTF16: Int? = nil) -> [ComposerSlashCommand] {
        guard let trigger = slashTrigger(cursorUTF16: cursorUTF16) else { return [] }
        return ComposerSlashCommandCatalog.matches(context, query: trigger.query)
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

    /// Replaces the active `/` token at `cursorUTF16` (or end of draft) with `replacement` (empty clears it).
    public func replaceActiveSlashToken(with replacement: String, cursorUTF16: Int? = nil) {
        guard let trigger = slashTrigger(cursorUTF16: cursorUTF16) else { return }
        let replaced = replaceTriggerRange(
            text: composerText,
            start: trigger.rangeStart,
            end: trigger.rangeEnd,
            insertion: replacement,
            appendSpace: false,
            swallowTrailingSpace: replacement.isEmpty
        )
        composerText = replaced.text
    }

    /// Runs the built-in parts of a picked command; returns the action for destinations the bar owns.
    @discardableResult
    public func applySlashCommand(_ command: ComposerSlashCommand) -> ComposerSlashCommand.Action? {
        applySlashCommand(command, cursorUTF16: (composerText as NSString).length).action
    }

    /// Caret-aware slash command application; returns the updated UTF-16 caret and any bar-owned action.
    public func applySlashCommand(
        _ command: ComposerSlashCommand,
        cursorUTF16: Int
    ) -> (cursorUTF16: Int, action: ComposerSlashCommand.Action?) {
        let nextCursor: Int
        if let trigger = slashTrigger(cursorUTF16: cursorUTF16) {
            let row = ComposerSlashCommandCatalog.triggerRow(for: command)
            let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: composerText)
            nextCursor = applyComposerText(applied.text, cursorUTF16: applied.cursorUTF16)
        } else {
            nextCursor = min(max(cursorUTF16, 0), (composerText as NSString).length)
        }
        switch command.action {
        case .insert:
            return (nextCursor, nil)
        case .openModelPicker:
            isModelPickerPresented = true
            return (nextCursor, nil)
        case .setInteractionMode(let mode):
            var next = composerConfig
            next.interactionMode = mode
            Task { await updateComposerConfiguration(next) }
            return (nextCursor, nil)
        case .addSecret:
            ComposerSecretState.shared.addSheetScope = draftKey
            return (nextCursor, nil)
        case .openStatus, .openBoard, .fork, .clear:
            return (nextCursor, command.action)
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
