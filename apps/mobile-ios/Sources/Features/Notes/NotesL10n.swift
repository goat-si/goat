import Foundation

/// Words of `Features/Notes/**` in the app's nine languages (S2-P1-14), reusing existing `GoatL10nKey` entries where
/// available. English is the catalog key. The Korean here is only the fallback for a missing entry.
public enum NotesL10n {
    /// Text looked up by its English source.
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    // MARK: - Route & List

    public static func title(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.notesTitle, locale: locale)
    }

    public static func introEditable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Notes sync with the selected hub. Offline edits queue until reconnected.",
            ko: "노트는 선택한 허브와 동기화돼요. 오프라인 수정은 다시 연결될 때까지 대기해요.",
            locale: locale
        )
    }

    public static func introSelectHub(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Select a hub to view and edit notes.",
            ko: "노트를 보고 편집할 허브를 선택하세요.",
            locale: locale
        )
    }

    public static func connectHubTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Connect a hub", ko: "허브 연결", locale: locale)
    }

    public static func connectHubDetail(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Pair with your hub to read and edit notes.",
            ko: "노트를 읽고 편집하려면 허브와 페어링해 주세요.",
            locale: locale
        )
    }

    public static func hubOfflineNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This hub is offline.", ko: "이 허브는 오프라인이에요.", locale: locale)
    }

    public static func newNotePathAccessibilityLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("New note path", ko: "새 노트 경로", locale: locale)
    }

    public static func createNote(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Create note", ko: "노트 만들기", locale: locale)
    }

    public static func readOnlyConnectionNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This connection has read-only access.",
            ko: "이 연결은 읽기 전용이에요.",
            locale: locale
        )
    }

    public static func hostReadOnlyNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This hub supports viewing notes only.",
            ko: "이 허브에서는 노트 보기만 지원해요.",
            locale: locale
        )
    }

    public static func partialListNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "The hub returned a partial list.",
            ko: "허브에서 일부 목록만 반환했어요.",
            locale: locale
        )
    }

    public static func connectingToHub(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Connecting to the hub…", ko: "허브에 연결하는 중…", locale: locale)
    }

    public static func emptyNotesTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No notes yet.", ko: "아직 노트가 없어요.", locale: locale)
    }

    public static func emptyNotesDetailEditable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Create a draft above.", ko: "위에서 새 노트를 만들어 보세요.", locale: locale)
    }

    public static func emptyNotesDetailReadOnly(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This hub has no notes to show.", ko: "이 허브에 표시할 노트가 없어요.", locale: locale)
    }

    public static func dismissNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionDismiss, locale: locale)
    }

    public static func revokedCreateError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This hub was revoked. Re-pair to create notes.",
            ko: "이 허브의 연결이 해제되었어요. 노트를 만들려면 다시 페어링하세요.",
            locale: locale
        )
    }

    public static func invalidPathMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Use note.md or folder/note.md without hidden or empty path segments.",
            ko: "숨김 폴더나 빈 경로 없이 note.md 또는 folder/note.md 형식으로 입력하세요.",
            locale: locale
        )
    }

    public static func duplicatePathMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "A note with this path already exists. Open it from the list.",
            ko: "같은 경로의 노트가 이미 있어요. 목록에서 열어 주세요.",
            locale: locale
        )
    }

    public static func groupPinned(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.threadsPinned, locale: locale)
    }

    public static func syncPending(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Draft in this session", ko: "이 세션의 초안", locale: locale)
    }

    public static func syncConflict(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Conflict needs review", ko: "충돌 확인 필요", locale: locale)
    }

    public static func statusLabel(_ status: GoatNoteStatus, locale: Locale = GoatL10n.activeLocale) -> String {
        switch status {
        case .idea: return pick("Idea", ko: "아이디어", locale: locale)
        case .doing: return pick("Doing", ko: "진행 중", locale: locale)
        case .done: return pick("Done", ko: "완료", locale: locale)
        }
    }

    public static func statusDraft(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Draft", ko: "초안", locale: locale)
    }

    // MARK: - Detail

    public static func loadingNote(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Loading note…", ko: "노트 불러오는 중…", locale: locale)
    }

    public static func saving(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Saving…", ko: "저장 중…", locale: locale)
    }

    public static func deleting(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Deleting…", ko: "삭제 중…", locale: locale)
    }

    public static func deleteNote(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Delete note", ko: "노트 삭제", locale: locale)
    }

    public static func deleteNoteConfirmTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Delete note?", ko: "노트를 삭제할까요?", locale: locale)
    }

    public static func deleteNoteConfirmMessage(path: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This removes \(path) from the hub.",
            ko: "허브에서 \(path) 노트를 삭제해요.",
            locale: locale
        )
    }

    public static func unsavedNoteTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Unsaved note", ko: "저장되지 않은 노트", locale: locale)
    }

    public static func unsavedNoteMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Save your edits on this phone before leaving, or discard them.",
            ko: "나가기 전에 이 기기에서 변경 사항을 저장하거나 취소하세요.",
            locale: locale
        )
    }

    public static func keepEditing(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Keep editing", ko: "계속 편집", locale: locale)
    }

    public static func discardEdits(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Discard edits", ko: "변경 취소", locale: locale)
    }

    public static func conflictBannerDetail(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Another change landed on the hub while this draft was edited.",
            ko: "이 초안을 편집하는 동안 허브에 다른 변경 사항이 반영되었어요.",
            locale: locale
        )
    }

    public static func compareVersions(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Compare versions", ko: "버전 비교", locale: locale)
    }

    public static func emptyNote(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Empty note", ko: "빈 노트", locale: locale)
    }

    public static func markdownEditorLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Note markdown editor", ko: "노트 마크다운 편집기", locale: locale)
    }

    public static func startWork(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Start work", ko: "작업 시작", locale: locale)
    }

    public static func startingWork(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Starting work…", ko: "작업 시작 중…", locale: locale)
    }

    // MARK: - Conflict

    public static func conflictLegend(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "+ Added on this phone · − Removed from the hub version",
            ko: "+ 이 기기에서 추가됨 · − 허브 버전에서 삭제됨",
            locale: locale
        )
    }

    public static func conflictKeepMineWarning(wholeBlock: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        let base = pick(
            "Keep mine can conflict again if the hub changes.",
            ko: "허브가 다시 변경되면 내 버전 유지 시 충돌이 다시 생길 수 있어요.",
            locale: locale
        )
        guard wholeBlock else { return base }
        let suffix = pick(
            " Large note: highlighting whole versions.",
            ko: " 긴 노트여서 전체 버전을 강조 표시해요.",
            locale: locale
        )
        return base + suffix
    }

    public static func onThisPhone(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("On this phone", ko: "이 기기", locale: locale)
    }

    public static func onTheHub(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("On the hub", ko: "허브", locale: locale)
    }

    public static func useTheirs(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Use theirs", ko: "허브 버전 사용", locale: locale)
    }

    public static func keepMine(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceTextInContext("note version", "Keep mine", locale: locale)
    }

    public static func noUnresolvedConflictTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No unresolved conflict", ko: "미해결 충돌 없음", locale: locale)
    }

    public static func noUnresolvedConflictDetail(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This note has no unresolved conflict.", ko: "이 노트에는 미해결 충돌이 없어요.", locale: locale)
    }

    // MARK: - Start Work

    public static func loadingTargets(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Loading targets…", ko: "대상 불러오는 중…", locale: locale)
    }

    public static func nodeSectionTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Node", ko: "노드", locale: locale)
    }

    public static func projectSectionTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Project", ko: "프로젝트", locale: locale)
    }

    public static func noProjectsOnNode(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No projects available on this node.", ko: "이 노드에서 사용할 수 있는 프로젝트가 없어요.", locale: locale)
    }

    public static func modelSectionTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Model", ko: "모델", locale: locale)
    }

    public static func defaultModel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Default model", ko: "기본 모델", locale: locale)
    }

    public static func thisHubLabel(_ hubLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This hub (\(hubLabel))", ko: "이 허브 (\(hubLabel))", locale: locale)
    }

    public static func revokedEditError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This hub was revoked. Re-pair to edit notes.",
            ko: "이 허브의 연결이 해제되었어요. 노트를 편집하려면 다시 페어링하세요.",
            locale: locale
        )
    }

    public static func unresolvedConflictSaveError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This note has an unresolved conflict. Compare versions to resolve.",
            ko: "이 노트에 미해결 충돌이 있어요. 버전을 비교해 해결하세요.",
            locale: locale
        )
    }

    public static func noteChangedOnHubError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This note changed on the hub. Compare versions to resolve.",
            ko: "허브에서 이 노트가 변경되었어요. 버전을 비교해 해결하세요.",
            locale: locale
        )
    }

    public static func revokedConflictResolveError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This hub was revoked. Re-pair to resolve note conflicts.",
            ko: "이 허브의 연결이 해제되었어요. 노트 충돌을 해결하려면 다시 페어링하세요.",
            locale: locale
        )
    }

    public static func noUnresolvedConflictError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No unresolved conflict.", ko: "미해결 충돌이 없어요.", locale: locale)
    }

    public static func newerLocalEditPendingError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "A newer local edit is still pending save.",
            ko: "더 최신 로컬 수정 사항이 아직 저장 대기 중이에요.",
            locale: locale
        )
    }

    public static func hubChangedAgainWhileSavingError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "The hub changed again while saving. Review the latest version.",
            ko: "저장하는 동안 허브가 다시 변경되었어요. 최신 버전을 확인하세요.",
            locale: locale
        )
    }
}
