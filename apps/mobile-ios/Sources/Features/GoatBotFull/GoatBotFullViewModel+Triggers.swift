import Foundation

/// The composer's / and @ menu (RN GoatBotComposer.tsx:160-255). The SwiftUI field reports no caret, so the trigger is
/// read at the end of the text, where typing happens.
extension GoatBotFullViewModel {
    var composerTrigger: ComposerTrigger? {
        // RN has trigger sources whenever the bot has a machine (useGoatBotTriggerSources.ts:106-117), so / works
        // before the workspace's machines and threads have loaded.
        guard bot != nil, chatCanSend else { return nil }
        guard let trigger = detectComposerTrigger(text: composerText, cursorUTF16: composerText.utf16.count) else { return nil }
        return dismissedTriggerKey == Self.key(trigger) ? nil : trigger
    }

    /// The rows the menu lists for the trigger at the end of the draft.
    public var composerSuggestions: [GoatBotSuggestion] {
        guard let trigger = composerTrigger else { return [] }
        return goatBotSuggestions(trigger: trigger, sources: botRelative(currentTriggerSources), canClear: canClearSession)
    }

    /// The workspace's machines and threads, or none while they load.
    private var currentTriggerSources: GoatBotTriggerSources {
        triggerSources ?? GoatBotTriggerSources(machines: [], threads: [])
    }

    /// RN canClear: the chat can send and a session reset can run.
    var canClearSession: Bool { chatCanSend && !resetBusy }

    public func pickSuggestion(_ item: GoatBotSuggestion) {
        guard let trigger = composerTrigger else { return }
        let result = replaceTriggerRange(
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
        if let residual = detectComposerTrigger(text: result.text, cursorUTF16: result.text.utf16.count),
           !goatBotSuggestions(trigger: residual, sources: botRelative(currentTriggerSources), canClear: canClearSession).isEmpty {
            dismissedTriggerKey = Self.key(residual)
            dismissedTriggerMinLength = result.text.utf16.count
        } else {
            dismissedTriggerKey = nil
        }
        if item.action == .clear {
            Task { await resetSession() }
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
        guard let dismissed = dismissedTriggerKey else { return }
        let next = detectComposerTrigger(text: composerText, cursorUTF16: composerText.utf16.count)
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
