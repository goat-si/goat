import Foundation

/// Copy for hunk actions, the staged section and diff context.
public enum ThreadReviewHunkL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func menuLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Hunk actions", ko: "헌크 작업", locale)
    }

    public static func action(_ action: GitPatchApplyAction, locale: Locale = GoatL10n.activeLocale) -> String {
        switch action {
        case .stage: pick("Stage", ko: "스테이지", locale)
        case .unstage: pick("Unstage", ko: "스테이지 해제", locale)
        case .revert: pick("Revert", ko: "되돌리기", locale)
        case .reapply: pick("Restore", ko: "복원", locale)
        }
    }

    public static func done(_ action: GitPatchApplyAction, locale: Locale = GoatL10n.activeLocale) -> String {
        switch action {
        case .stage: pick("Hunk staged", ko: "헌크를 스테이지했어요", locale)
        case .unstage: pick("Hunk unstaged", ko: "헌크 스테이지를 해제했어요", locale)
        case .revert: pick("Hunk reverted", ko: "헌크를 되돌렸어요", locale)
        case .reapply: pick("Hunk restored", ko: "헌크를 복원했어요", locale)
        }
    }

    public static func undo(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Undo", ko: "실행 취소", locale)
    }

    public static func dismiss(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Dismiss", ko: "닫기", locale)
    }

    public static func cancel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Cancel", ko: "취소", locale)
    }

    public static func revertTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Revert this hunk?", ko: "이 헌크를 되돌릴까요?", locale)
    }

    public static func revertMessage(path: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This removes the change from \(path) in the working tree. A copy you already staged stays staged. You can undo it right after.",
            ko: "작업 트리의 \(path)에서 이 변경을 제거해요. 이미 스테이지한 내용은 그대로 남아요. 바로 실행 취소할 수 있어요.",
            locale
        )
    }

    public static func alreadyStaged(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Part of this hunk is already staged. Open Staged to see it.",
            ko: "이 헌크의 일부는 이미 스테이지돼 있어요. 스테이지됨에서 확인하세요.",
            locale
        )
    }

    public static func stagedTooLarge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "The staged changes are too large to check on this phone, so this hunk was not staged.",
            ko: "스테이지된 변경이 너무 커서 이 휴대폰에서 확인할 수 없어요. 이 헌크는 스테이지하지 않았어요.",
            locale
        )
    }

    public static func stagedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Staged", ko: "스테이지됨", locale)
    }

    public static func stagedUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Couldn't load staged changes", ko: "스테이지된 변경을 불러오지 못했어요", locale)
    }

    public static func contextStale(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This file changed since the diff was read. Pull to refresh and try again.",
            ko: "diff를 읽은 뒤 이 파일이 바뀌었어요. 당겨서 새로 고친 뒤 다시 시도하세요.",
            locale
        )
    }

    public static func contextFailed(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Couldn't load more lines. Pull to refresh and try again.",
            ko: "줄을 더 불러오지 못했어요. 당겨서 새로 고친 뒤 다시 시도하세요.",
            locale
        )
    }

    static func displayedError(_ message: String, locale: Locale) -> String {
        let labels: [(Locale) -> String] = [
            { alreadyStaged(locale: $0) },
            { stagedTooLarge(locale: $0) },
            { stagedUnavailable(locale: $0) },
            { contextStale(locale: $0) },
            { contextFailed(locale: $0) },
            { GitInitPatchL10n.patchStale(locale: $0) },
        ]
        return message.split(separator: "\n", omittingEmptySubsequences: false).map { part in
            let line = String(part)
            for label in labels {
                if GoatSupportedLocale.allCases.contains(where: { label(Locale(identifier: $0.rawValue)) == line }) {
                    return label(locale)
                }
            }
            return line
        }.joined(separator: "\n")
    }

    public static func showLines(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count == 1
            ? pick("Show \(count) line", ko: "\(count)줄 표시", locale)
            : pick("Show \(count) lines", ko: "\(count)줄 표시", locale)
    }

    public static func showAbove(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Show \(count) lines above", ko: "위로 \(count)줄 표시", locale)
    }

    public static func showBelow(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Show \(count) lines below", ko: "아래로 \(count)줄 표시", locale)
    }

    public static func showMoreBelow(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Show more lines", ko: "줄 더 표시", locale)
    }
}
