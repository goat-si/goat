import Foundation
import Observation

/// Observable companion state for bot composer triggers (`addressedBotTarget` "To <bot>" chip &
/// unknown typed `@handle` guard) stored per `GoatBotFullViewModel` instance with automatic weak cleanup.
@MainActor
@Observable
final class GoatBotComposerTriggerState {
    var addressedTarget: GoatBotComposerTarget?
    var addressedGeneration: Int = -1
    var unknownHandle: String?
    /// Several bots have the refused name.
    var isAmbiguousHandle = false
    var unknownHandleDraftText: String = ""
    /// The bot a `/clear` or `/compact` was addressed to, and the text that asked for it.
    var refusedCommand: (target: GoatBotComposerTarget, text: String)?
    /// What the person chose for the last send. The key warning goes on with it.
    var lastFollowUp: ComposerFollowUpBehavior?
}

@MainActor
private enum GoatBotComposerTriggerStateRegistry {
    private static let table = NSMapTable<AnyObject, GoatBotComposerTriggerState>.weakToStrongObjects()

    static func state(for model: GoatBotFullViewModel) -> GoatBotComposerTriggerState {
        if let existing = table.object(forKey: model) {
            return existing
        }
        let fresh = GoatBotComposerTriggerState()
        table.setObject(fresh, forKey: model)
        return fresh
    }
}

/// The composer's `$`, `@` and `/` menu (RN `GoatBotComposer.tsx:160-255`, `goatBotComposerTriggers.ts`).
extension GoatBotFullViewModel {
    private var triggerState: GoatBotComposerTriggerState {
        GoatBotComposerTriggerStateRegistry.state(for: self)
    }

    /// Active recipient bot picked via `@` (shown above the composer as `"To <bot>"`).
    /// Automatically clears when switching chats or bots (`generation` changes).
    public var addressedBotTarget: GoatBotComposerTarget? {
        let state = triggerState
        guard state.addressedGeneration == generation else { return nil }
        return state.addressedTarget
    }

    /// Unknown hand-typed leading `@handle` that refused send; clears automatically once `composerText` changes.
    public var unknownBotHandle: String? {
        let state = triggerState
        guard state.unknownHandleDraftText == composerText else { return nil }
        return state.unknownHandle
    }

    /// Whether the refused name is one that several bots have.
    var isAmbiguousBotHandle: Bool { unknownBotHandle != nil && triggerState.isAmbiguousHandle }

    /// The listed bot behind `addressedBotTarget`, for its face and current name.
    var addressedBot: GoatBotFullBot? {
        guard let target = addressedBotTarget else { return nil }
        let raw = HostScopedThreadID.rawThreadID(from: target.botID)
        return bots.first { $0.id == target.botID }
            ?? bots.first { HostScopedThreadID.rawThreadID(from: $0.id) == raw && $0.machineID == bot?.machineID }
    }

    /// The bot a session command was refused for. It goes once the text changes.
    public var refusedBotCommandTarget: GoatBotComposerTarget? {
        guard let refused = triggerState.refusedCommand, refused.text == composerText else { return nil }
        return refused.target
    }

    public func clearAddressedBotTarget() {
        let state = triggerState
        state.addressedTarget = nil
        state.addressedGeneration = generation
        state.unknownHandle = nil
        saveDraft()
    }

    /// RN `canOpenModel`: `/model` appears only when a bot model state exists and can be changed.
    var canOfferModelSlashCommand: Bool {
        guard chatCanSend, let state = activeModelState ?? bot?.modelState else { return false }
        return state.canChange
    }

    var composerTrigger: ComposerTrigger? {
        guard bot != nil, chatCanSend else { return nil }
        let typed = composerTriggerText
        guard let trigger = goatBotExtractTrigger(text: typed, cursorUTF16: typed.utf16.count),
              trigger.kind != .pullRequest
        else { return nil }
        return dismissedTriggerKey == Self.key(trigger) ? nil : trigger
    }

    /// The rows the menu lists for the trigger at the end of the draft.
    public var composerSuggestions: [GoatBotSuggestion] {
        guard let trigger = composerTrigger else { return [] }
        return goatBotSuggestions(
            trigger: trigger,
            sources: resolvedTriggerSources,
            canClear: canClearSession,
            canOpenModel: canOfferModelSlashCommand
        )
    }

    /// Workspace sources enriched with live active bots (other bots before current bot) and bot-relative thread labels.
    var resolvedTriggerSources: GoatBotTriggerSources {
        var sources = triggerSources ?? GoatBotTriggerSources(machines: [], threads: [])
        if sources.skills.isEmpty {
            let live = GoatBotLiveTriggerSkillsStore.shared.skills(forEnvironmentID: bot?.machineID)
            let fallback = live.isEmpty
                ? GoatBotLiveTriggerSkillsCache.shared.skills(forEnvironmentID: bot?.machineID)
                : live
            if !fallback.isEmpty { sources.skills = fallback }
        }
        if sources.bots.isEmpty, !bots.isEmpty {
            let mapped = bots.map { entry in
                GoatBotTriggerBot(
                    botID: entry.id,
                    name: entry.name,
                    isMain: entry.isMain,
                    purpose: nil,
                    face: entry.face,
                    machineID: entry.machineID,
                    sessionThreadID: entry.chats.first.map { ComposerRemoteThreadIDParser.parse($0.id).rawThreadID }
                )
            }
            sources.bots = selectBotTriggerTargets(bots: mapped, currentBotID: bot?.id)
        } else if !sources.bots.isEmpty {
            sources.bots = selectBotTriggerTargets(bots: sources.bots, currentBotID: bot?.id)
        }
        // The host writes to its own bots only, and two computers can each have a bot of one id.
        if let own = bot?.machineID { sources.bots.removeAll { $0.machineID != nil && $0.machineID != own } }
        return botRelative(sources)
    }

    /// RN canClear: the chat can send and a session reset can run. The demo has no session to reset.
    var canClearSession: Bool { chatCanSend && !resetBusy && !isDemo }

    public func pickSuggestion(_ item: GoatBotSuggestion) {
        guard let trigger = composerTrigger else { return }
        var insertion = item.insert ?? ""
        if item.kind == .bot, !isAtMessageStart(trigger), let picked = item.bot, let session = picked.sessionThreadID {
            // Inside a message the bot is only named. At its start, below, it is who the message goes to.
            let rawID = HostScopedThreadID.rawThreadID(from: picked.botID)
            ComposerThreadMentionRegistry.shared.register(
                bot: CrossThreadBot(botID: rawID, name: picked.name, isMain: picked.isMain, face: picked.face, machineID: picked.machineID),
                rawThreadID: session
            )
            insertion = goatBotThreadLink(id: session, title: picked.name)
                + KoreanAddressParticle.typed(in: trigger.query, after: [picked.name, formatGoatBotAtHandle(name: picked.name, fallbackID: rawID)])
        } else if item.kind == .bot, let pickedBotID = item.botID {
            let result = goatBotReplaceTriggerToken(
                text: shownComposerText,
                start: trigger.rangeStart,
                end: trigger.rangeEnd,
                insertion: "",
                appendSpace: false,
                swallowTrailingSpace: true
            )
            shownComposerText = result.text
            dismissedTriggerKey = nil
            let state = triggerState
            state.unknownHandle = nil
            let target = pickBotComposerTarget(
                botID: pickedBotID,
                bots: resolvedTriggerSources.bots,
                currentBotID: bot?.id ?? ""
            )
            state.addressedTarget = target
            state.addressedGeneration = generation
            saveDraft()
            return
        }
        let result = goatBotReplaceTriggerToken(
            text: shownComposerText,
            start: trigger.rangeStart,
            end: trigger.rangeEnd,
            insertion: insertion,
            appendSpace: item.insert != nil,
            swallowTrailingSpace: item.insert == nil ? true : nil
        )
        shownComposerText = result.text
        let typed = composerTriggerText
        // RN GoatBotComposer.tsx:219-237: the inserted @handle can still read as a trigger (a machine name, or a thread
        // title of up to three words); when it would still list rows it is dismissed, so the menu closes.
        if let residual = goatBotExtractTrigger(text: typed, cursorUTF16: typed.utf16.count),
           residual.kind != .pullRequest,
           !goatBotSuggestions(
               trigger: residual,
               sources: resolvedTriggerSources,
               canClear: canClearSession,
               canOpenModel: canOfferModelSlashCommand
           ).isEmpty {
            dismissedTriggerKey = Self.key(residual)
            dismissedTriggerMinLength = typed.utf16.count
        } else {
            dismissedTriggerKey = nil
        }
        if item.action == .clear {
            Task { await resetSession() }
        } else if item.action == .model {
            presentModelPicker()
        }
    }

    private func isAtMessageStart(_ trigger: ComposerTrigger) -> Bool {
        (shownComposerText as NSString).substring(to: min(trigger.rangeStart, shownComposerText.utf16.count)).allSatisfy(\.isWhitespace)
    }

    /// Send path used by `GoatBotComposerBar`: enforces `/clear`, `/model`, `"To <bot>"` chip targeting,
    /// and hand-typed leading `@handle` validation (refusing unknown handles instead of misrouting).
    public func sendWithComposerTriggers() { sendWithComposerTriggers(followUp: nil) }

    func sendAfterKeyWarning() { sendWithComposerTriggers(followUp: triggerState.lastFollowUp) }

    func sendWithComposerTriggers(followUp: ComposerFollowUpBehavior?) {
        if queuedEdit != nil {
            Task { await submitQueuedEdit() }
            return
        }
        let trimmed = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        let recipient = addressedBotTarget
        let state = triggerState
        state.lastFollowUp = followUp
        if recipient == nil, interceptsClear(trimmed) {
            composerText = ""
            state.unknownHandle = nil
            Task { await resetSession() }
            return
        }
        if recipient == nil, attachmentSlotsInUse == 0, canOfferModelSlashCommand, trimmed.lowercased() == "/model" {
            composerText = ""
            state.unknownHandle = nil
            presentModelPicker()
            return
        }
        let sources = resolvedTriggerSources
        let typed: GoatBotTypedAddress
        if recipient == nil, let currentID = bot?.id, !sources.bots.isEmpty {
            typed = readTypedBotAddress(
                text: composerText,
                bots: sources.bots,
                currentBotID: currentID,
                machines: sources.machines
            )
        } else {
            typed = .none
        }
        switch typed {
        case .unknown(let handle), .ambiguous(let handle):
            state.unknownHandle = handle
            if case .ambiguous = typed { state.isAmbiguousHandle = true } else { state.isAmbiguousHandle = false }
            state.unknownHandleDraftText = composerText
            return
        case .bot(let typedTarget, let body):
            state.unknownHandle = nil
            let cleanBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
            sendAddressed(cleanBody, to: typedTarget)
        case .none:
            state.unknownHandle = nil
            if let recipient {
                sendAddressed(trimmed, to: recipient)
            } else {
                send(followUp: followUp)
            }
        }
    }

    /// The host writes a message to another bot into that bot's chat only, so its row leaves this one once it is sent.
    private func sendAddressed(_ text: String, to target: GoatBotComposerTarget) {
        guard !isGoatBotSessionCommand(text) else {
            triggerState.refusedCommand = (target, composerText)
            return
        }
        guard ComposerSecretState.shared.allowsText(composerText.trimmingCharacters(in: .whitespacesAndNewlines), in: secretScope),
              allowsAIData(to: target, resume: { $0.sendAddressed(text, to: target) }) else { return }
        guard attachmentsBeingPrepared == 0, !text.isEmpty || !attachments.isEmpty,
              enqueueMessage(text, attachments: attachments, quote: composerQuote, to: target) else { return }
        composerText = ""
        composerQuote = nil
        attachments = []
        clearAddressedBotTarget()
        draftStore?.flush()
    }

    /// Retry sends to the bot the message was addressed to; the outbox remembers it.
    public func retryTriggerAware(rowID: String) { retry(rowID: rowID) }

    /// Restores the `"To <bot>"` recipient chip when editing a failed cross-bot message and clears its bridge entry.
    public func editTriggerAware(rowID: String) {
        guard canEdit(rowID: rowID) else { return }
        if let target = GoatBotPendingSendTargetBridge.shared.peek(clientKey: rowID) {
            let state = triggerState
            state.addressedTarget = target
            state.addressedGeneration = generation
            state.unknownHandle = nil
            GoatBotPendingSendTargetBridge.shared.remove(clientKey: rowID)
        }
        edit(rowID: rowID)
    }

    /// Discards a failed message and removes any pending cross-bot target entry for `rowID`.
    public func discardTriggerAware(rowID: String) {
        GoatBotPendingSendTargetBridge.shared.remove(clientKey: rowID)
        discard(rowID: rowID)
    }

    public func dismissSuggestions() {
        guard let trigger = composerTrigger else { return }
        dismissedTriggerKey = Self.key(trigger)
        dismissedTriggerMinLength = composerTriggerText.utf16.count
    }

    /// RN syncDismissedTrigger (GoatBotComposer.tsx:184-192): a dismissal lasts while the same trigger is being typed
    /// on; text shorter than at the dismissal, or text that no longer ends in that trigger, opens the menu again.
    func syncDismissedTrigger() {
        let state = triggerState
        if state.unknownHandle != nil, state.unknownHandleDraftText != composerText {
            state.unknownHandle = nil
        }
        guard let dismissed = dismissedTriggerKey else { return }
        let typed = composerTriggerText
        let next = goatBotExtractTrigger(text: typed, cursorUTF16: typed.utf16.count)
        if next.map(Self.key) != dismissed || typed.utf16.count < dismissedTriggerMinLength {
            dismissedTriggerKey = nil
        }
    }

    /// RN send intercept: exactly "/clear" with no attachments resets the session and sends nothing.
    func interceptsClear(_ text: String) -> Bool {
        canClearSession && attachmentSlotsInUse == 0 && text.lowercased() == "/clear"
    }

    private static func key(_ trigger: ComposerTrigger) -> String { "\(trigger.kind.rawValue):\(trigger.rangeStart)" }

    /// A thread on the bot's own machine needs no "(on …)"; machines are compared by id, since two can share a name.
    private func botRelative(_ sources: GoatBotTriggerSources) -> GoatBotTriggerSources {
        guard let own = bot?.machineID else { return sources }
        var copy = sources
        copy.threads = sources.threads.map {
            $0.machineID == own ? GoatBotTriggerThread(id: $0.id, title: $0.title, machine: nil, machineID: own) : $0
        }
        return copy
    }
}
