import Foundation

/// Text for saved note drafts, note files and linked threads. English matches RN `NoteRouteScreen.tsx`, `useNoteFiles.ts`
/// and `NoteLinkedThread.tsx`.
public extension NotesL10n {
    /// Text looked up by its English source.
    private static func text(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    // MARK: Saved drafts

    static func draftWaitingToSync(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Saved on this phone · syncs when connected", "이 기기에 저장됨 · 연결되면 동기화해요", locale)
    }

    static func syncing(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Syncing…", "동기화 중…", locale)
    }

    static func refreshAndSync(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Refresh / sync", "새로고침 / 동기화", locale)
    }

    static func discardSavedEdits(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Discard saved edits", "저장된 수정 삭제", locale)
    }

    static func discardSavedEditsTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Discard saved edits?", "저장된 수정을 삭제할까요?", locale)
    }

    static func discardSavedEditsMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        text(
            "This removes this phone's draft. It does not delete a note already saved on the hub.",
            "이 기기의 초안을 삭제해요. 허브에 이미 저장된 노트는 삭제되지 않아요.",
            locale
        )
    }

    static func discardConfirm(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Discard", "삭제", locale)
    }

    static func draftChangedBeforeDiscard(locale: Locale = GoatL10n.activeLocale) -> String {
        text(
            "The draft changed or started syncing. Review it before discarding.",
            "초안이 변경되었거나 동기화가 시작됐어요. 확인한 뒤 삭제해 주세요.",
            locale
        )
    }

    static func deleteBlockedByDraft(locale: Locale = GoatL10n.activeLocale) -> String {
        text(
            "This phone has edits for this note. Sync or discard them before deleting.",
            "이 기기에 이 노트의 수정 사항이 있어요. 동기화하거나 삭제한 뒤 노트를 삭제해 주세요.",
            locale
        )
    }

    static func noteStillSyncing(locale: Locale = GoatL10n.activeLocale) -> String {
        text(
            "This note is still syncing. Your edits are saved on this phone.",
            "이 노트를 아직 동기화하고 있어요. 수정 사항은 이 기기에 저장됐어요.",
            locale
        )
    }

    /// The reason saved with a draft, in the app's language. The conflict text is saved in English.
    static func savedDraftError(_ saved: String) -> String {
        saved == GoatNoteOutboxEntry.changedOnHubError ? noteChangedOnHubError() : saved
    }

    // MARK: Note files

    static func noteFileNeedsPairing(locale: Locale = GoatL10n.activeLocale) -> String {
        text(
            "Pair this phone with that computer to open files in its notes.",
            "노트의 파일을 열려면 이 기기를 해당 컴퓨터와 페어링해 주세요.",
            locale
        )
    }

    static func couldNotOpenFile(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Could not open file", "파일을 열 수 없어요", locale)
    }

    static func noteFileUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        text("This file is not in your notes.", "노트에 없는 파일이에요.", locale)
    }

    static func noteLinkNotAnAttachment(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Only files attached to a note open here.", "노트에 첨부된 파일만 여기에서 열 수 있어요.", locale)
    }

    static func noteFileNotPermitted(locale: Locale = GoatL10n.activeLocale) -> String {
        text("This connection cannot read files on the hub.", "이 연결로는 허브의 파일을 읽을 수 없어요.", locale)
    }

    // MARK: Linked threads

    static func linkedThread(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Thread", "스레드", locale)
    }

    static func thisHub(locale: Locale = GoatL10n.activeLocale) -> String {
        text("This hub", "이 허브", locale)
    }

    static func openThread(locale: Locale = GoatL10n.activeLocale) -> String {
        text("Open thread", "스레드 열기", locale)
    }

    static func noResultYet(locale: Locale = GoatL10n.activeLocale) -> String {
        text("No result yet", "아직 결과 없음", locale)
    }

    static func noResultReported(locale: Locale = GoatL10n.activeLocale) -> String {
        text("No result reported", "보고된 결과 없음", locale)
    }

    /// A run status or outcome from the host (RN `statusLabels.ts` `localizeThreadStatus` and `localizeRunOutcome`).
    /// An unknown value is shown as readable text.
    static func runState(_ raw: String, locale: Locale = GoatL10n.activeLocale) -> String {
        let words = raw.replacingOccurrences(of: "-", with: "_").split(whereSeparator: { $0 == "_" || $0.isWhitespace })
        switch words.joined(separator: "_").lowercased() {
        case "running": return text("Running", "실행 중", locale)
        case "working", "in_progress", "active": return text("Working", "작업 중", locale)
        case "idle": return text("Idle", "대기", locale)
        case "waiting": return text("Waiting", "기다리는 중", locale)
        case "pending": return text("Pending", "보류 중", locale)
        case "queued": return text("Queued", "대기열에 있음", locale)
        case "starting": return text("Starting", "시작 중", locale)
        case "completed", "succeeded", "success", "done": return text("Completed", "완료", locale)
        case "failed", "failure", "error": return text("Failed", "실패", locale)
        case "cancelled", "canceled": return text("Cancelled", "취소됨", locale)
        case "interrupted": return text("Interrupted", "중단됨", locale)
        case "stopped": return text("Stopped", "멈춤", locale)
        case "paused": return text("Paused", "일시 정지됨", locale)
        case "blocked": return text("Blocked", "막힘", locale)
        case "needs_attention", "needs_you", "needs_human", "needs_input": return text("Needs you", "확인 필요", locale)
        case "expired": return text("Expired", "만료됨", locale)
        default:
            let readable = words.joined(separator: " ").lowercased()
            return readable.prefix(1).uppercased() + readable.dropFirst()
        }
    }
}
