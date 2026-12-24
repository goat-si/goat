import Foundation

/// The row a run ends with when nothing else says why it ended (`apps/web/src/timeline/projectThread.ts:674-693`), and
/// which failed workspace preparation the thread still waits on.
extension LiveGoatCoreClientFeedProjection {
    struct RunFacts {
        /// Runs whose log already holds the failure.
        var explainedRunIDs: Set<String> = []
        var currentPreparationID: String?
        /// The machine sets the thread's worktree up now. No run says so: the messages wait for one.
        var isPreparingWorkspace = false
    }

    /// The run of the newest line that names one.
    static func lastRunID(in lines: [[String: Any]]) -> String? {
        LiveGoatCoreClientProjections.sortedEntriesBySeqAscending(lines).lazy.reversed().compactMap { ($0["runId"] as? String)?.feedTrimmedNonEmpty }.first
    }

    static func firstDate(ofRun runID: String, in lines: [[String: Any]]) -> Date? {
        lines.lazy.filter { ($0["runId"] as? String) == runID }.compactMap { LiveGoatCoreClientProjections.parseDates($0).createdAt }.first
    }

    /// `ownLines` leaves out the history of a fork's parent: its workspace is not this thread's.
    static func runFacts(lines: [[String: Any]], ownLines: [[String: Any]]) -> RunFacts {
        var facts = RunFacts()
        for line in lines where (line["type"] as? String) == "item.completed" {
            guard let item = line["item"] as? [String: Any],
                  let runID = (line["runId"] as? String)?.feedTrimmedNonEmpty ?? (item["runId"] as? String)?.feedTrimmedNonEmpty else { continue }
            switch (item["type"] as? String)?.lowercased() {
            // A retry that recovered or was stopped does not explain a later failure.
            case "error": if ["failed", nil].contains((item["status"] as? String)?.lowercased()) { facts.explainedRunIDs.insert(runID) }
            case "workspace_preparation": facts.explainedRunIDs.insert(runID)
            default: break
            }
        }
        for line in ownLines {
            if (line["type"] as? String) == "run.started" {
                facts.currentPreparationID = nil
                facts.isPreparingWorkspace = false
            }
            if let workspace = line["workspace"] as? [String: Any] {
                let preparation = workspace["preparation"] as? String
                facts.isPreparingWorkspace = preparation == "preparing"
                if preparation != "failed" { facts.currentPreparationID = nil }
            }
            if let item = line["item"] as? [String: Any], (item["type"] as? String)?.lowercased() == "workspace_preparation" {
                facts.currentPreparationID = item["id"] as? String
                facts.isPreparingWorkspace = false
            }
        }
        return facts
    }

    static func runEndActivity(
        _ line: [String: Any], runID: String?, date: Date, facts: RunFacts, locale: Locale = GoatL10n.activeLocale
    ) -> ThreadFeedActivity? {
        guard let runID else { return nil }
        let reason = (line["reason"] as? String)?.feedTrimmedNonEmpty
        switch ((line["outcome"] as? String) ?? "completed").lowercased() {
        case "failed":
            guard !facts.explainedRunIDs.contains(runID) else { return nil }
            return ThreadFeedActivity(
                id: "run-end:\(runID)", createdAt: date, runID: runID, kind: .error, lifecycle: .failed,
                label: GoatL10n.sourceText("Run failed", ko: "실행 실패", locale: locale),
                detail: reason ?? GoatL10n.sourceText("The run failed.", ko: "실행이 실패했습니다.", locale: locale),
                indicatesFailure: true, isProminentItem: true
            )
        case "interrupted", "cancelled":
            return stopped(runID, date, reason ?? GoatL10n.sourceText("The run was stopped.", ko: "실행이 중지되었습니다.", locale: locale), locale)
        case "unknown":
            return stopped(runID, date, reason ?? GoatL10n.sourceText("The run ended without a result.", ko: "결과 없이 실행이 끝났습니다.", locale: locale), locale)
        default:
            return nil
        }
    }

    private static func stopped(_ runID: String, _ date: Date, _ reason: String, _ locale: Locale) -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: "run-end:\(runID)", createdAt: date, runID: runID, kind: .runInterruptResult, lifecycle: .stopped,
            label: GoatL10n.sourceText("Run interrupted", ko: "실행 중단됨", locale: locale), detail: reason, isProminentItem: true
        )
    }

    /// A context compaction and how it went (`contextCompactionLabel`, packages/client-runtime/src/work-log/presentation.ts).
    static func compactionActivity(_ item: [String: Any], id: String, runID: String?, date: Date, isRunning: Bool) -> ThreadFeedActivity {
        let lifecycle: ThreadFeedLifecycle
        let label: String
        switch (item["status"] as? String)?.lowercased() {
        case "failed", "error": (lifecycle, label) = (.failed, ThreadDetailCopy.compactionFailed())
        case "cancelled", "interrupted": (lifecycle, label) = (.stopped, ThreadDetailCopy.compactionStopped())
        case _ where isRunning: (lifecycle, label) = (.inProgress, ThreadDetailCopy.compacting())
        default:
            let before = (item["beforeTokenCount"] as? NSNumber)?.intValue, after = (item["afterTokenCount"] as? NSNumber)?.intValue
            let tokens = before.flatMap { before in after.map { (UsageFormatting.formatTokens(before), UsageFormatting.formatTokens($0)) } }
            (lifecycle, label) = (.completed, ThreadDetailCopy.compacted(tokens: tokens.map { (before: $0.0, after: $0.1) }))
        }
        return ThreadFeedActivity(
            id: id, createdAt: date, runID: runID, kind: .compaction, lifecycle: lifecycle, action: .other, label: label,
            detail: (item["summary"] as? String)?.feedTrimmedNonEmpty, indicatesFailure: lifecycle == .failed
        )
    }
}
