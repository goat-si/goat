import Foundation

/// Words of saving and editing artifacts in the app's nine languages (`Resources/Localizable.xcstrings`).
enum ArtifactL10n {
    enum Key: String, CaseIterable, Sendable {
        case saveAs = "artifact_save_as"
        case saving = "artifact_saving"
        case saved = "artifact_saved"
        case saveFailed = "artifact_save_failed"
        case saveOffline = "artifact_save_offline"
        case tooLarge = "artifact_too_large"
        case untitled = "artifact_untitled"
        case editText = "artifact_edit_text"
        case text = "artifact_text"
        case conflict = "artifact_conflict"
        case openLatest = "artifact_open_latest"
        case useLatest = "artifact_use_latest"
        case keepDraft = "artifact_keep_draft"
        case latestContent = "artifact_latest_content"
        case newerVersion = "artifact_newer_version"
        case discardTitle = "artifact_discard_title"
        case discard = "artifact_discard"
        case keepEditing = "artifact_keep_editing"
        case updateFailed = "artifact_update_failed"
        case previewTooLarge = "artifact_preview_too_large"
        case previewTooLargeDetail = "artifact_preview_too_large_detail"
        case showSource = "artifact_show_source"
        case unavailable = "artifact_unavailable"
    }

    static func string(_ key: Key, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(forKey: key.rawValue, defaultValue: key.rawValue, locale: locale)
    }

    /// How a version was made: the host's word, "create" for one, in the app's language. An unknown word stays as sent.
    static func change(_ wire: String) -> String {
        switch wire {
        case "create": GoatL10n.sourceTextInContext("artifact version", "create")
        case "patch": GoatL10n.sourceTextInContext("artifact version", "patch")
        case "replace": GoatL10n.sourceTextInContext("artifact version", "replace")
        case "restore": GoatL10n.sourceTextInContext("artifact version", "restore")
        default: wire
        }
    }

    static func format(_ key: Key, locale: Locale = GoatL10n.activeLocale, _ arguments: any CVarArg...) -> String {
        String(format: string(key, locale: locale), locale: locale, arguments: arguments)
    }
}
