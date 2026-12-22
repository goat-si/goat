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
    var unknownHandleDraftText: String = ""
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

    public func clearAddressedBotTarget() {
        let state = triggerState
        state.addressedTarget = nil
        state.addressedGeneration = generation
        state.unknownHandle = nil
    }

    /// RN `canOpenModel`: `/model` appears only when a bot model state exists and can be changed.
    var canOfferModelSlashCommand: Bool {
        guard chatCanSend, let state = activeModelState ?? bot?.modelState else { return false }
        return state.canChange
    }

    var composerTrigger: ComposerTrigger? {
        guard bot != nil, chatCanSend else { return nil }
        guard let trigger = goatBotExtractTrigger(text: composerText, cursorUTF16: composerText.utf16.count),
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
                    machineID: entry.machineID
                )
            }
            sources.bots = selectBotTriggerTargets(bots: mapped, currentBotID: bot?.id)
        } else if !sources.bots.isEmpty {
            sources.bots = selectBotTriggerTargets(bots: sources.bots, currentBotID: bot?.id)
        }
        return botRelative(sources)
    }

    /// RN canClear: the chat can send and a session reset can run.
    var canClearSession: Bool { chatCanSend && !resetBusy }

    public func pickSuggestion(_ item: GoatBotSuggestion) {
        guard let trigger = composerTrigger else { return }
        if item.kind == .bot, let pickedBotID = item.botID {
            let result = goatBotReplaceTriggerToken(
                text: composerText,
                start: trigger.rangeStart,
                end: trigger.rangeEnd,
                insertion: "",
                appendSpace: false,
                swallowTrailingSpace: true
            )
            composerText = result.text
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
            return
        }
        let result = goatBotReplaceTriggerToken(
            text: composerText,
            start: trigger.rangeStart,
            end: trigger.rangeEnd,
            insertion: item.insert ?? "",
            appendSpace: item.insert != nil,
            swallowTrailingSpace: item.insert == nil ? true : nil
        )
        composerText = result.text
        // RN GoatBotComposer.tsx:219-237: the inserted @handle can still read as a trigger (a machine name, or a thread
        // title of up to three words); when it would still list rows it is dismissed, so the menu closes.
        if let residual = goatBotExtractTrigger(text: result.text, cursorUTF16: result.text.utf16.count),
           residual.kind != .pullRequest,
           !goatBotSuggestions(
               trigger: residual,
               sources: resolvedTriggerSources,
               canClear: canClearSession,
               canOpenModel: canOfferModelSlashCommand
           ).isEmpty {
            dismissedTriggerKey = Self.key(residual)
            dismissedTriggerMinLength = result.text.utf16.count
        } else {
            dismissedTriggerKey = nil
        }
        if item.action == .clear {
            Task { await resetSession() }
        } else if item.action == .model {
            presentModelPicker()
        }
    }

    /// Send path used by `GoatBotComposerBar`: enforces `/clear`, `/model`, `"To <bot>"` chip targeting,
    /// and hand-typed leading `@handle` validation (refusing unknown handles instead of misrouting).
    public func sendWithComposerTriggers() {
        let trimmed = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        let recipient = addressedBotTarget
        let state = triggerState
        if recipient == nil, interceptsClear(trimmed) {
            composerText = ""
            state.unknownHandle = nil
            Task { await resetSession() }
            return
        }
        if recipient == nil, attachments.isEmpty, canOfferModelSlashCommand, trimmed.lowercased() == "/model" {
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
        case .unknown(let handle):
            state.unknownHandle = handle
            state.unknownHandleDraftText = composerText
            return
        case .bot(let typedTarget, let body):
            state.unknownHandle = nil
            let cleanBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !cleanBody.isEmpty || !attachments.isEmpty, chatCanSend else { return }
            let staged = attachments
            composerText = ""
            attachments = []
            clearAddressedBotTarget()
            dispatchAddressedBotMessage(text: cleanBody, attachments: staged, target: typedTarget)
        case .none:
            state.unknownHandle = nil
            if let recipient {
                guard !trimmed.isEmpty || !attachments.isEmpty, chatCanSend else { return }
                let staged = attachments
                composerText = ""
                attachments = []
                clearAddressedBotTarget()
                dispatchAddressedBotMessage(text: trimmed, attachments: staged, target: recipient)
            } else {
                send()
            }
        }
    }

    /// Retries a failed message while preserving cross-bot `local-bot-*` routing cleanup (removing the
    /// temporary local row from the source chat on delivery instead of leaving a phantom `.sent` bubble).
    public func retryTriggerAware(rowID: String) {
        guard rowID.hasPrefix("local-bot-"),
              let target = GoatBotPendingSendTargetBridge.shared.peek(clientKey: rowID),
              let index = rowIndexByID[rowID],
              chatCanSend, let bot, let chatID
        else {
            retry(rowID: rowID)
            return
        }
        switch rows[index].delivery {
        case .failed(rejection: nil, _), .waitingForConnection: break
        default: return
        }
        let text = rows[index].text
        let sent = sentAttachmentsByKey[rowID] ?? []
        rows[index].delivery = .sending
        refreshFeedRow(at: index)
        runAddressedBotSend(
            key: rowID,
            botID: bot.id,
            chatID: chatID,
            text: text,
            attachments: sent,
            target: target
        )
    }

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

    /// Sends a cross-bot `@<bot>` addressed message keyed strictly by `clientKey`:
    /// - Keeps the target registered across transient failures so Retry delivers to the addressed bot.
    /// - Removes the temporary local row from the source chat once routed (host writes only to target bot's chat).
    private func dispatchAddressedBotMessage(
        text: String,
        attachments sent: [ComposerAttachmentItem],
        target: GoatBotComposerTarget
    ) {
        guard chatCanSend, let bot, let chatID else { return }
        nextClientKey += 1
        let key = "local-bot-\(UUID().uuidString)"
        GoatBotPendingSendTargetBridge.shared.register(target, clientKey: key)
        let row = GoatBotChatRow(id: key, kind: .user, text: text, createdAt: now(), delivery: .sending, attachments: sent.map(ThreadMessageAttachment.init(onPhone:)))
        var next = rows
        next.append(row)
        replaceRows(next)
        clearUnreadOnUserSend()
        sentAttachmentsByKey[key] = sent
        runAddressedBotSend(
            key: key,
            botID: bot.id,
            chatID: chatID,
            text: text,
            attachments: sent,
            target: target
        )
    }

    private func runAddressedBotSend(
        key: String,
        botID: String,
        chatID: String,
        text: String,
        attachments sent: [ComposerAttachmentItem],
        target: GoatBotComposerTarget
    ) {
        GoatBotPendingSendTargetBridge.shared.register(target, clientKey: key)
        let captured = generation
        Task { [weak self] in
            guard let self else { return }
            do {
                try await self.service.send(botID: botID, chatID: chatID, text: text, attachments: sent, clientKey: key)
                GoatBotPendingSendTargetBridge.shared.remove(clientKey: key)
                guard captured == self.generation else { return }
                // Host routed this input to the target bot's session thread; remove the temporary row from source chat.
                self.sentAttachmentsByKey[key] = nil
                self.optimisticBaselineUserCountByKey[key] = nil
                self.replaceRows(self.rows.filter { $0.id != key })
            } catch {
                guard captured == self.generation, let index = self.rowIndexByID[key] else { return }
                let (rejection, reason) = Self.classifySendFailure(error)
                self.rows[index].delivery = .failed(rejection: rejection, reason: reason)
                self.refreshFeedRow(at: index)
            }
        }
    }

    public func dismissSuggestions() {
        guard let trigger = composerTrigger else { return }
        dismissedTriggerKey = Self.key(trigger)
        dismissedTriggerMinLength = composerText.utf16.count
    }

    /// RN syncDismissedTrigger (GoatBotComposer.tsx:184-192): a dismissal lasts while the same trigger is being typed
    /// on; text shorter than at the dismissal, or text that no longer ends in that trigger, opens the menu again.
    func syncDismissedTrigger() {
        let state = triggerState
        if state.unknownHandle != nil, state.unknownHandleDraftText != composerText {
            state.unknownHandle = nil
        }
        guard let dismissed = dismissedTriggerKey else { return }
        let next = goatBotExtractTrigger(text: composerText, cursorUTF16: composerText.utf16.count)
        if next.map(Self.key) != dismissed || composerText.utf16.count < dismissedTriggerMinLength {
            dismissedTriggerKey = nil
        }
    }

    /// RN send intercept: exactly "/clear" with no attachments resets the session and sends nothing.
    func interceptsClear(_ text: String) -> Bool {
        canClearSession && attachments.isEmpty && text.lowercased() == "/clear"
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
