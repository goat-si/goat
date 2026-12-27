import Foundation

/// EN/KO copy for review sections, files that are not loaded yet and saved comments.
public enum ThreadReviewSectionL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func changes(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Changes", ko: "변경 사항", locale)
    }

    public static func turn(_ number: Int?, locale: Locale = GoatL10n.activeLocale) -> String {
        guard let number else { return pick("Turn", ko: "턴", locale) }
        return pick("Turn \(number)", ko: "턴 \(number)", locale)
    }

    public static func filesChanged(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count == 1
            ? pick("1 file changed", ko: "파일 \(count)개 변경", locale)
            : pick("\(count) files changed", ko: "파일 \(count)개 변경", locale)
    }

    public static func branchUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Couldn't read the branch changes", ko: "브랜치 변경 사항을 읽지 못했어요", locale)
    }

    public static func patchMissing(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("The host returned no patch.", ko: "호스트가 패치를 보내지 않았어요.", locale)
    }

    public static func noCheckpoint(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This turn has no recorded changes to show.", ko: "이 턴에는 볼 수 있는 변경 기록이 없어요.", locale)
    }

    public static func turnStillRunning(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This turn's changes appear here when it finishes.", ko: "턴이 끝나면 변경 사항이 여기에 표시돼요.", locale)
    }

    public static func unavailableTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Diff unavailable", ko: "diff를 볼 수 없음", locale)
    }

    public static func loadingDiff(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Loading diff…", ko: "diff 불러오는 중…", locale)
    }

    public static func loadDiff(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Load diff", ko: "diff 불러오기", locale)
    }

    public static func notLoadedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Diff not loaded", ko: "불러오지 않은 diff", locale)
    }

    public static func notLoadedMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Large reviews load their files in parts.", ko: "큰 리뷰는 파일을 나누어 불러와요.", locale)
    }

    public static func tooLargeTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Diff too large", ko: "너무 큰 diff", locale)
    }

    public static func tooLargeMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("This file's diff is over the host's size limit.", ko: "이 파일의 diff가 호스트의 크기 한도를 넘어요.", locale)
    }

    public static func savedComment(_ range: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Comment in draft · \(range)", ko: "초안에 저장된 댓글 · \(range)", locale)
    }
}
