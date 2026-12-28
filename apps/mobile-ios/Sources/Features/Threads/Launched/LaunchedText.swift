import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The words of group lines, job rows and their sheets. They have the names and the wording of the Android app
/// (`strings_launched_threads.xml`), in every language.
enum LaunchedText {
    enum Key: String, CaseIterable {
        case running = "launched_running", unread = "launched_unread", job = "launched_job"
        case openThreads = "launched_open_threads", openJob = "launched_open_job", openPastJobs = "launched_open_past_jobs"
        case show = "launched_show", filterRunning = "launched_filter_running", filterUnread = "launched_filter_unread", filterAll = "launched_filter_all"
        case emptyRunning = "launched_empty_running", emptyUnread = "launched_empty_unread", emptyAll = "launched_empty_all"
        case loading = "launched_loading", loadFailed = "launched_load_failed"
        case jobsLoading = "launched_jobs_loading", jobsLoadFailed = "launched_jobs_load_failed"
        case statusNeedsYou = "launched_status_needs_you", statusFailed = "launched_status_failed", statusDone = "launched_status_done"
        case completed = "launched_completed", moreActive = "launched_more_active"
        case pastTitle = "launched_past_title", pastEmpty = "launched_past_empty"
        case pullRequest = "thread_pr_single", pullRequestOpen = "thread_pr_open", pullRequestDraft = "thread_pr_draft"
        case pullRequestMerged = "thread_pr_merged", pullRequestClosed = "thread_pr_closed", pullRequestPending = "thread_pr_pending"
    }

    /// Words that change with the number. The catalog has one entry for each form.
    enum Counted: String, CaseIterable { case threads = "launched_threads", needsYou = "launched_needs_you", pastJobs = "launched_past_jobs" }

    /// The forms of the languages the app ships. A language without a form has the words of `other` there.
    enum Form: String, CaseIterable {
        case one, few, many, other

        init(_ count: Int, _ locale: Locale) {
            switch GoatSupportedLocale.resolve(from: locale) {
            case .ja, .ko, .zh: self = .other
            case .de, .en, .es: self = count == 1 ? .one : .other
            case .fr, .ptBR: self = count < 2 ? .one : .other
            case .ru:
                let (last, lastTwo) = (count % 10, count % 100)
                if last == 1, lastTwo != 11 { self = .one }
                else if (2...4).contains(last), !(12...14).contains(lastTwo) { self = .few }
                else { self = .many }
            }
        }
    }

    static func text(_ key: Key, _ locale: Locale) -> String { GoatL10n.string(forKey: key.rawValue, defaultValue: key.rawValue, locale: locale) }

    static func counted(_ words: Counted, _ count: Int, _ locale: Locale) -> String {
        let key = "\(words.rawValue)_\(Form(count, locale).rawValue)"
        return fill(GoatL10n.string(forKey: key, defaultValue: key, locale: locale), number(count, locale))
    }

    private static func number(_ count: Int, _ locale: Locale) -> String { count.formatted(.number.locale(locale)) }
    private static func fill(_ template: String, _ values: String...) -> String { String(format: template, arguments: values) }

    // MARK: - Lines

    /// "1,475 threads · 13 running · 42 unread", and "Job" at the end for a job.
    static func summary(_ counts: LaunchedGroupCounts, isJob: Bool = false, _ locale: Locale) -> String {
        groupSummaryParts(isJob: isJob, counts: counts.core).map { part($0, locale) }.joined(separator: " · ")
    }

    /// The same without the number of threads, for a project whose name stands beside its number.
    static func news(_ counts: LaunchedGroupCounts, _ locale: Locale) -> String {
        groupSummaryParts(isJob: false, counts: counts.core).filter { if case .threads = $0 { false } else { true } }
            .map { part($0, locale) }.joined(separator: " · ")
    }

    private static func part(_ part: FfiGroupSummaryPart, _ locale: Locale) -> String {
        switch part {
        case .threads(let count): counted(.threads, Int(clamping: count), locale)
        case .needsYou(let count): counted(.needsYou, Int(clamping: count), locale)
        case .running(let count): fill(text(.running, locale), number(Int(clamping: count), locale))
        case .unread(let count): fill(text(.unread, locale), number(Int(clamping: count), locale))
        case .job: text(.job, locale)
        }
    }

    /// The last line of the list.
    static func pastJobs(_ count: Int, _ locale: Locale) -> String { counted(.pastJobs, count, locale) }

    // MARK: - Sheets

    static func filter(_ filter: FfiGroupFilter, _ locale: Locale) -> String {
        switch filter {
        case .running: text(.filterRunning, locale)
        case .unread: text(.filterUnread, locale)
        case .all: text(.filterAll, locale)
        }
    }

    static func empty(_ filter: FfiGroupFilter, _ locale: Locale) -> String {
        switch filter {
        case .running: text(.emptyRunning, locale)
        case .unread: text(.emptyUnread, locale)
        case .all: text(.emptyAll, locale)
        }
    }

    static func status(_ status: FfiJobStatus, _ locale: Locale) -> String {
        switch status {
        case .needsYou: text(.statusNeedsYou, locale)
        case .running: text(.filterRunning, locale)
        case .failed: text(.statusFailed, locale)
        case .done: text(.statusDone, locale)
        }
    }

    static func markAllRead(_ locale: Locale) -> String { GoatL10n.sourceText("Mark all as read", locale: locale) }

    // MARK: - Chips

    /// The chip shows the number and an icon. This says the rest.
    static func pullRequest(_ pull: FfiJobPullRequest, _ locale: Locale) -> String {
        pullRequest(Int(pull.number), pullRequestState(pull.state, isDraft: pull.isDraft, locale), locale) + ", " + pull.title
    }

    static func pullRequest(_ number: Int, _ state: String, _ locale: Locale) -> String {
        fill(text(.pullRequest, locale), String(number), state)
    }

    static func pullRequestState(_ state: String?, isDraft: Bool, _ locale: Locale) -> String {
        let key: Key = switch state?.lowercased() {
        case "merged": .pullRequestMerged
        case "closed": .pullRequestClosed
        case _ where isDraft: .pullRequestDraft
        case "open": .pullRequestOpen
        default: .pullRequestPending
        }
        return text(key, locale)
    }

    static func artifact(_ artifact: FfiJobArtifact, _ locale: Locale) -> String {
        GoatL10n.sourceText("Artifact", locale: locale) + ", " + artifact.title
    }
}
