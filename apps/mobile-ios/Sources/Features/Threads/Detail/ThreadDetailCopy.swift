import Foundation

/// Words of the thread screen that live in `Resources/Localizable.xcstrings` in every language. The English here shows only when
/// a key is missing there.
enum ThreadDetailCopy {
    private static func text(_ key: String, _ english: String, _ locale: Locale?, _ arguments: any CVarArg...) -> String {
        let format = GoatL10n.string(forKey: "thread_\(key)", defaultValue: english, locale: locale)
        return arguments.isEmpty ? format : String(format: format, locale: locale ?? GoatL10n.activeLocale, arguments: arguments)
    }

    static func openBrowser(_ locale: Locale? = nil) -> String { text("open_browser", "Open browser", locale) }

    // MARK: - Delivery

    /// The computer's name, or "the computer" while nothing names it.
    static func machine(_ name: String?, _ locale: Locale? = nil) -> String {
        guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else {
            return text("delivery_the_computer", "the computer", locale)
        }
        return name
    }

    static func sending(_ locale: Locale? = nil) -> String { text("delivery_sending", "Sending…", locale) }
    static func now(_ locale: Locale? = nil) -> String { text("delivery_now", "Now", locale) }
    static func pending(_ locale: Locale? = nil) -> String { text("delivery_pending", "Pending", locale) }
    static func waitingForConnection(_ locale: Locale? = nil) -> String { text("delivery_waiting", "Waiting for connection", locale) }
    static func uploadFailed(_ locale: Locale? = nil) -> String {
        text("delivery_upload_failed", "Attachment upload failed. Retry to send this message.", locale)
    }
    static func planUnavailable(on machine: String?, _ locale: Locale? = nil) -> String {
        text(
            "delivery_plan_unavailable", "Plan mode isn't available for this engine on %@. Switch to Build, then send again.", locale,
            self.machine(machine, locale)
        )
    }
    static func unconfirmed(by machine: String?, _ locale: Locale? = nil) -> String {
        text("delivery_unconfirmed", "The connection dropped before %@ confirmed the message.", locale, self.machine(machine, locale))
    }
    static func queuedOffline(_ machine: String?, _ locale: Locale? = nil) -> String {
        capitalized(text("delivery_queued_offline", "%@ is offline. Your message is sent when it is back.", locale, self.machine(machine, locale)))
    }
    static func check(_ locale: Locale? = nil) -> String { text("delivery_check", "Check", locale) }
    static func resend(_ locale: Locale? = nil) -> String { text("delivery_resend", "Resend", locale) }
    static func discard(_ locale: Locale? = nil) -> String { text("delivery_discard", "Discard", locale) }
    static func notFound(_ locale: Locale? = nil) -> String {
        text("delivery_not_found", "This message isn't in the thread. Resend or discard it.", locale)
    }
    static func checkFailed(_ machine: String?, _ locale: Locale? = nil) -> String {
        capitalized(text("delivery_check_failed", "Couldn't reach %@ to check.", locale, self.machine(machine, locale)))
    }

    // MARK: - Edit and resend

    static func restoreFiles(_ locale: Locale? = nil) -> String { text("restore_files_title", "Files that change", locale) }
    static func restoreAdded(_ locale: Locale? = nil) -> String { text("restore_added", "Added", locale) }
    static func restoreEdited(_ locale: Locale? = nil) -> String { text("restore_edited", "Edited", locale) }
    static func restoreDeleted(_ locale: Locale? = nil) -> String { text("restore_deleted", "Deleted", locale) }
    static func restoreOutside(_ locale: Locale? = nil) -> String {
        text("restore_outside", "Edited outside GOAT. These edits are lost.", locale)
    }
    static func showChanges(_ locale: Locale? = nil) -> String { text("restore_show_changes", "Show changes", locale) }
    static func hideChanges(_ locale: Locale? = nil) -> String { text("restore_hide_changes", "Hide changes", locale) }
    static func changesCut(_ locale: Locale? = nil) -> String {
        text("restore_cut", "Only the first part of the changes is shown.", locale)
    }
    static func resendUnconfirmed(by machine: String?, _ locale: Locale? = nil) -> String {
        capitalized(text(
            "resend_unconfirmed", "%@ did not confirm the resend. Resend asks again and does not run the message twice.", locale,
            self.machine(machine, locale)
        ))
    }
    static func resendReplaced(_ locale: Locale? = nil) -> String {
        text("resend_replaced", "This message already has a newer version. Close this and edit that one.", locale)
    }

    // MARK: - Model

    static func modelHeld(_ model: String, _ locale: Locale? = nil) -> String {
        text("model_held", "%@ starts after this turn.", locale, model)
    }
    static func mayHaveStarted(_ locale: Locale? = nil) -> String {
        text(
            "local_may_have_started",
            "These messages may already run in another thread. Look at the thread list first. Work locally then starts them again.", locale
        )
    }

    static func workHidden(_ locale: Locale? = nil) -> String { text("work_hidden", "Tool calls are hidden", locale) }
    static func workHiddenDetail(_ locale: Locale? = nil) -> String {
        text("work_hidden_detail", "This thread has nothing else to show yet. Settings > Threads > Tool calls brings them back.", locale)
    }

    static func switchModelNow(_ locale: Locale? = nil) -> String { text("model_switch_now", "Stop turn and switch", locale) }

    // MARK: - Approval of a call in a script

    static func approvalBlocked(_ locale: Locale? = nil) -> String { text("approval_blocked", "Waiting for approval", locale) }
    static func approvalArguments(_ locale: Locale? = nil) -> String { text("approval_arguments", "Arguments", locale) }
    static func approvalStepsDone(_ locale: Locale? = nil) -> String { text("approval_steps_done", "Already done", locale) }

    // MARK: - Work log

    static func compacting(_ locale: Locale? = nil) -> String { text("compaction_running", "Compacting context", locale) }
    static func compacted(tokens: (before: String, after: String)?, _ locale: Locale? = nil) -> String {
        guard let tokens else { return text("compaction_done", "Context compacted", locale) }
        return text("compaction_done_tokens", "Context compacted %1$@ → %2$@ tokens", locale, tokens.before, tokens.after)
    }
    static func compactionFailed(_ locale: Locale? = nil) -> String { text("compaction_failed", "Context compaction failed", locale) }
    static func compactionStopped(_ locale: Locale? = nil) -> String { text("compaction_stopped", "Context compaction stopped", locale) }
    static func hooksUntrusted(_ locale: Locale? = nil) -> String {
        text("hooks_untrusted", "Codex skipped hooks that are not trusted yet. Trust them in Codex on the computer.", locale)
    }

    /// A sentence that starts with "the computer". Names keep their own spelling: only the stand-in is lowercase.
    private static func capitalized(_ sentence: String) -> String {
        guard let first = sentence.first, first.isLowercase, ["the ", "der ", "el ", "l'", "o ", "компьютер"].contains(where: sentence.hasPrefix) else { return sentence }
        return first.uppercased() + sentence.dropFirst()
    }
}
