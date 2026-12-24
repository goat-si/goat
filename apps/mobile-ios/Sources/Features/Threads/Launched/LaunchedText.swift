import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The words of group lines, job rows and their sheets.
enum LaunchedText {
    static func text(_ english: GoatL10nSourceText, _ korean: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(english, ko: korean, locale: locale)
    }

    /// "1,475 threads · 13 running · 42 unread", and "Job" at the end for a job.
    static func summary(_ counts: LaunchedGroupCounts, isJob: Bool = false, _ locale: Locale) -> String {
        groupSummaryParts(isJob: isJob, counts: counts.core).map { part($0, locale) }.joined(separator: " · ")
    }

    private static func part(_ part: FfiGroupSummaryPart, _ locale: Locale) -> String {
        func number(_ count: UInt64) -> String { count.formatted(.number.locale(locale)) }
        switch part {
        case .threads(let count):
            let value = number(count)
            return count == 1 ? text("1 thread", "스레드 1개", locale) : text("\(value) threads", "스레드 \(value)개", locale)
        case .needsYou(let count):
            let value = number(count)
            return count == 1 ? text("1 needs you", "1개 확인 필요", locale) : text("\(value) need you", "\(value)개 확인 필요", locale)
        case .running(let count):
            let value = number(count)
            return text("\(value) running", "\(value)개 실행 중", locale)
        case .unread(let count):
            let value = number(count)
            return text("\(value) unread", "\(value)개 읽지 않음", locale)
        case .job: return text("Job", "작업", locale)
        }
    }

    /// The last line of the list.
    static func pastJobs(_ count: Int, _ locale: Locale) -> String {
        let value = count.formatted(.number.locale(locale))
        return count == 1 ? text("1 past job", "지난 작업 1개", locale) : text("\(value) past jobs", "지난 작업 \(value)개", locale)
    }

    static func filter(_ filter: FfiGroupFilter, _ locale: Locale) -> String {
        switch filter {
        case .running: text("Running", "실행 중", locale)
        case .unread: text("Unread", "읽지 않음", locale)
        case .all: text("All", "전체", locale)
        }
    }

    static func empty(_ filter: FfiGroupFilter, _ locale: Locale) -> String {
        switch filter {
        case .running: text("Nothing is running.", "실행 중인 스레드가 없습니다.", locale)
        case .unread: text("Nothing is unread.", "읽지 않은 스레드가 없습니다.", locale)
        case .all: text("No threads.", "스레드가 없습니다.", locale)
        }
    }

    static func status(_ status: FfiJobStatus, _ locale: Locale) -> String {
        switch status {
        case .needsYou: needsYou(locale)
        case .running: text("Running", "실행 중", locale)
        case .failed: text("Failed", "실패", locale)
        case .done: text("Done", "완료", locale)
        }
    }

    /// The chip shows the number and an icon. This says the rest.
    static func pullRequest(_ pull: FfiJobPullRequest, _ locale: Locale) -> String {
        let state = switch pull.state.lowercased() {
        case "merged": text("Merged", "병합됨", locale)
        case "closed": text("Closed", "닫힘", locale)
        default: pull.isDraft ? text("Draft", "초안", locale) : text("Open", "열림", locale)
        }
        return text("Pull request #\(String(pull.number)), \(state), \(pull.title)", "풀 리퀘스트 #\(pull.number), \(state), \(pull.title)", locale)
    }

    static func needsYou(_ locale: Locale) -> String { text("Needs you", "확인 필요", locale) }
    static func completed(_ locale: Locale) -> String { text("Completed", "완료됨", locale) }
    static func markAllRead(_ locale: Locale) -> String { text("Mark all as read", "모두 읽음으로 표시", locale) }
    static func loading(_ locale: Locale) -> String { text("Loading", "불러오는 중", locale) }
    static func retry(_ locale: Locale) -> String { text("Load failed · Retry", "불러오지 못함 · 다시 시도", locale) }
    static func opensThreads(_ locale: Locale) -> String { text("Opens these threads", "이 스레드들을 엽니다", locale) }
    static func pastJobsTitle(_ locale: Locale) -> String { text("Past jobs", "지난 작업", locale) }
    static func noPastJobs(_ locale: Locale) -> String { text("No past jobs.", "지난 작업이 없습니다.", locale) }
    static func opensPastJobs(_ locale: Locale) -> String { text("Opens the past jobs", "지난 작업을 엽니다", locale) }
    static func opensJob(_ locale: Locale) -> String { text("Opens the job", "작업을 엽니다", locale) }
    static func moreActive(_ locale: Locale) -> String {
        text("Some running threads are not listed here.", "일부 실행 중인 스레드는 여기에 표시되지 않습니다.", locale)
    }
}
