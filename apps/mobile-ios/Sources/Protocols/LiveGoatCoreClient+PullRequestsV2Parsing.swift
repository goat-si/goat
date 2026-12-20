import Foundation

/// Pure JSON -> Swift model decoders for `LiveGoatCoreClient+PullRequestsV2.swift`.
extension LiveGoatCoreClient {
    static func parsePullRequestListResponse(
        _ root: [String: Any],
        environmentID: String,
        environmentLabel: String,
        defaultProjectID: String
    ) -> (items: [PullRequestListEntry], nextCursor: String?) {
        let container = (root["pullRequestList"] as? [String: Any]) ?? root
        let arr = (container["pullRequests"] as? [[String: Any]])
            ?? (container["items"] as? [[String: Any]])
            ?? []
        let items = arr.compactMap {
            parsePullRequestEntry($0, environmentID: environmentID, environmentLabel: environmentLabel, defaultProjectID: defaultProjectID)
        }
        let nextCursor = (container["nextCursor"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        return (items, nextCursor)
    }

    static func parsePullRequestEntry(
        _ dict: [String: Any],
        environmentID: String,
        environmentLabel: String,
        defaultProjectID: String
    ) -> PullRequestListEntry? {
        let number = (dict["number"] as? Int) ?? Int(LiveGoatCoreClientProjections.uint64Value(dict["number"]) ?? 0)
        guard number > 0 else { return nil }
        let repo = (dict["repository"] as? String) ?? (dict["repo"] as? String) ?? ""
        let stateRaw = ((dict["state"] as? String) ?? "open").lowercased()
        let isDraft = (dict["isDraft"] as? Bool) ?? (dict["draft"] as? Bool) ?? (stateRaw == "draft")
        let state: PrState = switch stateRaw {
        case "merged": .merged
        case "closed": .closed
        case "draft": .draft
        default: isDraft ? .draft : .open
        }
        let author: PullRequestActor? = {
            if let a = dict["author"] as? [String: Any], let login = a["login"] as? String {
                return PullRequestActor(
                    login: login,
                    name: a["name"] as? String,
                    avatarUrl: a["avatarUrl"] as? String,
                    isBot: (a["isBot"] as? Bool) ?? false
                )
            }
            if let login = dict["author"] as? String, !login.isEmpty {
                return PullRequestActor(login: login)
            }
            return nil
        }()
        let labels: [PullRequestLabelItem] = ((dict["labels"] as? [[String: Any]]) ?? []).compactMap { l in
            guard let name = l["name"] as? String, !name.isEmpty else { return nil }
            return PullRequestLabelItem(name: name, color: l["color"] as? String, description: l["description"] as? String, isApplied: true)
        }
        let checksRaw = ((dict["checksState"] as? String) ?? ((dict["checkRollup"] as? [String: Any])?["state"] as? String) ?? "").lowercased()
        let checksState: PrCheckRollupState = switch checksRaw {
        case "passing", "success": .passing
        case "failing", "failure", "error": .failing
        case "pending", "in_progress": .pending
        default: .empty
        }
        let reviewRaw = ((dict["reviewDecision"] as? String) ?? "").lowercased()
        let reviewDecision = PullRequestListReviewStatus(rawValue: reviewRaw) ?? .none
        let mergeRaw = ((dict["mergeability"] as? String) ?? (dict["mergeable"] as? String) ?? "").lowercased()
        let mergeability: PrMergeableState = switch mergeRaw {
        case "mergeable", "clean": .mergeable
        case "conflicting", "dirty": .conflicting
        case "blocked": .blocked
        default: .unknown
        }
        let stack: PullRequestStackPosition? = (dict["stack"] as? [String: Any]).flatMap { s in
            guard let pos = s["position"] as? Int, let total = s["total"] as? Int else { return nil }
            return PullRequestStackPosition(position: pos, total: total)
        }
        return PullRequestListEntry(
            environmentId: environmentID,
            environmentLabel: environmentLabel,
            projectId: (dict["projectId"] as? String) ?? defaultProjectID,
            projectName: dict["projectName"] as? String,
            repository: repo,
            number: number,
            host: dict["host"] as? String,
            title: (dict["title"] as? String) ?? "PR #\(number)",
            url: (dict["url"] as? String) ?? "https://github.com/\(repo)/pull/\(number)",
            state: state,
            isDraft: isDraft,
            mergeability: mergeability,
            author: author,
            headBranch: (dict["headBranch"] as? String) ?? (dict["headRef"] as? String) ?? "",
            baseBranch: (dict["baseBranch"] as? String) ?? (dict["baseRef"] as? String) ?? "",
            headSha: (dict["headSha"] as? String) ?? "",
            labels: labels,
            checksState: checksState,
            reviewDecision: reviewDecision,
            viewerReviewRequested: (dict["viewerReviewRequested"] as? Bool) ?? false,
            viewerIsAuthor: (dict["viewerIsAuthor"] as? Bool) ?? false,
            additions: (dict["additions"] as? Int) ?? 0,
            deletions: (dict["deletions"] as? Int) ?? 0,
            changedFiles: (dict["changedFiles"] as? Int) ?? 0,
            stack: stack,
            createdAtMs: LiveGoatCoreClientProjections.uint64Value(dict["createdAtMs"]) ?? 0,
            updatedAtMs: LiveGoatCoreClientProjections.uint64Value(dict["updatedAtMs"]) ?? 0,
            canWrite: (dict["canWrite"] as? Bool) ?? true
        )
    }

    static func parsePullRequestDetailRecord(
        _ root: [String: Any],
        target: GoatPullRequestTarget,
        environmentLabel: String
    ) -> PullRequestDetailRecord {
        let detailObj = (root["pullRequestDetail"] as? [String: Any])
            ?? (root["pullRequest"] as? [String: Any])
            ?? root
        let entry = parsePullRequestEntry(
            detailObj,
            environmentID: target.environmentId,
            environmentLabel: environmentLabel,
            defaultProjectID: target.projectId
        ) ?? PullRequestListEntry(
            environmentId: target.environmentId,
            environmentLabel: environmentLabel,
            projectId: target.projectId,
            repository: target.repository,
            number: target.number,
            host: target.host,
            title: (detailObj["title"] as? String) ?? "PR #\(target.number)",
            url: target.navigationUrl ?? "https://github.com/\(target.repository)/pull/\(target.number)",
            state: .open,
            headBranch: "",
            baseBranch: "",
            headSha: (detailObj["headSha"] as? String) ?? ""
        )
        let checks: [PrCheckRunItem] = ((detailObj["checks"] as? [[String: Any]]) ?? []).enumerated().map { idx, c in
            let statusRaw = ((c["status"] as? String) ?? "completed").lowercased()
            let status = PrCheckStatus(rawValue: statusRaw) ?? .completed
            let conclusionRaw = ((c["conclusion"] as? String) ?? "neutral").lowercased()
            let conclusion = PrCheckConclusion(rawValue: conclusionRaw) ?? .neutral
            return PrCheckRunItem(
                checkID: (c["id"] as? String) ?? (c["checkId"] as? String) ?? "chk-\(idx)",
                name: (c["name"] as? String) ?? "Check \(idx + 1)",
                status: status,
                conclusion: conclusion,
                detailsURL: (c["detailsUrl"] as? String) ?? (c["url"] as? String),
                updatedAtMs: LiveGoatCoreClientProjections.uint64Value(c["updatedAtMs"])
            )
        }
        let reviewers: [PullRequestReviewerEntry] = ((detailObj["reviewers"] as? [[String: Any]]) ?? []).compactMap { r in
            guard let login = (r["login"] as? String) ?? (r["id"] as? String), !login.isEmpty else { return nil }
            return PullRequestReviewerEntry(
                id: (r["id"] as? String) ?? login,
                login: login,
                name: r["name"] as? String,
                avatarUrl: r["avatarUrl"] as? String,
                isTeam: (r["isTeam"] as? Bool) ?? false,
                reviewState: r["reviewState"] as? String,
                isOutdated: (r["isOutdated"] as? Bool) ?? false,
                isRequested: (r["isRequested"] as? Bool) ?? false
            )
        }
        let reactions = parseReactions(detailObj["reactions"] as? [[String: Any]])
        return PullRequestDetailRecord(
            entry: entry,
            body: (detailObj["body"] as? String) ?? "",
            checks: checks,
            checksUrl: detailObj["checksUrl"] as? String,
            reviewers: reviewers,
            maintainerCanModify: (detailObj["maintainerCanModify"] as? Bool) ?? false,
            autoMergeMethod: (detailObj["autoMergeMethod"] as? String).flatMap { PrMergeMethod(rawValue: $0.lowercased()) },
            mergeBlockedReason: detailObj["mergeBlockedReason"] as? String,
            behindBy: (detailObj["behindBy"] as? Int) ?? 0,
            reactions: reactions,
            capabilities: PullRequestCapabilities(canWrite: entry.canWrite),
            isConnected: true
        )
    }

    static func parsePullRequestActivityRecord(_ root: [String: Any]) -> PullRequestActivityRecord {
        let container = (root["pullRequestTimeline"] as? [String: Any]) ?? root
        let rawComments = (container["comments"] as? [[String: Any]]) ?? []
        let comments: [PullRequestActivityComment] = rawComments.compactMap { c in
            guard let id = c["id"] as? String else { return nil }
            let kind = (c["kind"] as? String).flatMap(PullRequestCommentKind.init(rawValue:)) ?? .issueComment
            let author = (c["author"] as? [String: Any]).flatMap { a -> PullRequestActor? in
                guard let login = a["login"] as? String else { return nil }
                return PullRequestActor(login: login, name: a["name"] as? String, avatarUrl: a["avatarUrl"] as? String, isBot: (a["isBot"] as? Bool) ?? false)
            }
            return PullRequestActivityComment(
                id: id,
                kind: kind,
                author: author,
                body: (c["body"] as? String) ?? "",
                path: c["path"] as? String,
                reviewState: c["reviewState"] as? String,
                createdAtMs: LiveGoatCoreClientProjections.uint64Value(c["createdAtMs"]) ?? 0,
                canEdit: (c["canEdit"] as? Bool) ?? false,
                reactions: parseReactions(c["reactions"] as? [[String: Any]])
            )
        }
        let rawThreads = (container["discussions"] as? [[String: Any]])
            ?? (container["reviewThreads"] as? [[String: Any]])
            ?? []
        let discussions: [PullRequestActivityThread] = rawThreads.compactMap { t in
            guard let id = t["id"] as? String else { return nil }
            let thread = parseReviewThread(t, fallbackID: id, fallbackResolved: false)
            let starter = (t["starter"] as? [String: Any]).flatMap { a -> PullRequestActor? in
                guard let login = a["login"] as? String else { return nil }
                return PullRequestActor(login: login, name: a["name"] as? String, avatarUrl: a["avatarUrl"] as? String, isBot: (a["isBot"] as? Bool) ?? false)
            }
            return PullRequestActivityThread(
                id: id,
                thread: thread,
                starter: starter,
                createdAtMs: LiveGoatCoreClientProjections.uint64Value(t["createdAtMs"]) ?? 0,
                nextCommentsCursor: t["nextCommentsCursor"] as? String
            )
        }
        let rawCommits = (container["commits"] as? [[String: Any]]) ?? []
        let commits: [PullRequestActivityCommit] = rawCommits.compactMap { cm in
            guard let oid = (cm["oid"] as? String) ?? (cm["sha"] as? String) else { return nil }
            let author = (cm["author"] as? [String: Any]).flatMap { a -> PullRequestActor? in
                guard let login = a["login"] as? String else { return nil }
                return PullRequestActor(login: login, name: a["name"] as? String, avatarUrl: a["avatarUrl"] as? String, isBot: (a["isBot"] as? Bool) ?? false)
            }
            return PullRequestActivityCommit(
                oid: oid,
                messageHeadline: (cm["messageHeadline"] as? String) ?? (cm["message"] as? String) ?? "",
                author: author,
                committedAtMs: LiveGoatCoreClientProjections.uint64Value(cm["committedAtMs"]) ?? 0
            )
        }
        return PullRequestActivityRecord(
            comments: comments,
            discussions: discussions,
            commits: commits,
            prReactions: parseReactions(container["prReactions"] as? [[String: Any]]),
            truncated: (container["truncated"] as? Bool) ?? false
        )
    }

    static func parseReviewThread(
        _ dict: [String: Any],
        fallbackID: String,
        fallbackResolved: Bool
    ) -> ReviewThread {
        let rawComments = (dict["comments"] as? [[String: Any]]) ?? []
        let comments: [ReviewThreadComment] = rawComments.enumerated().map { idx, c in
            ReviewThreadComment(
                id: (c["id"] as? String) ?? "rc-\(idx)",
                authorLogin: ((c["author"] as? [String: Any])?["login"] as? String) ?? (c["authorLogin"] as? String),
                body: (c["body"] as? String) ?? "",
                createdAtMs: LiveGoatCoreClientProjections.uint64Value(c["createdAtMs"]) ?? 0
            )
        }
        let sideRaw = ((dict["side"] as? String) ?? "right").lowercased()
        let side: ReviewDiffSide = (sideRaw == "left" || sideRaw == "old") ? .left : .right
        return ReviewThread(
            id: (dict["id"] as? String) ?? fallbackID,
            path: dict["path"] as? String,
            line: dict["line"] as? Int,
            side: side,
            isResolved: (dict["isResolved"] as? Bool) ?? (dict["resolved"] as? Bool) ?? fallbackResolved,
            isOutdated: (dict["isOutdated"] as? Bool) ?? false,
            comments: comments,
            commentCount: (dict["commentCount"] as? Int) ?? comments.count
        )
    }

    static func parsePullRequestDiffPage(_ root: [String: Any]) -> PullRequestDiffPage {
        let container = (root["pullRequestDiff"] as? [String: Any]) ?? root
        let rawFiles = (container["files"] as? [[String: Any]]) ?? []
        let files: [DiffFileDetail] = rawFiles.compactMap { f in
            guard let path = (f["path"] as? String) ?? (f["newPath"] as? String), !path.isEmpty else { return nil }
            let hunksRaw = (f["hunks"] as? [[String: Any]]) ?? []
            let hunks: [DiffHunkItem] = hunksRaw.enumerated().map { idx, h in
                let linesRaw = (h["lines"] as? [[String: Any]]) ?? []
                let lines: [DiffLineItem] = linesRaw.map { l in
                    let kindStr = ((l["kind"] as? String) ?? "context").lowercased()
                    let kind: DiffLineKind = switch kindStr {
                    case "addition", "add", "+": .addition
                    case "deletion", "del", "-": .deletion
                    case "no_newline": .noNewline
                    default: .context
                    }
                    return DiffLineItem(
                        kind: kind,
                        oldLine: l["oldLine"] as? Int,
                        newLine: l["newLine"] as? Int,
                        content: (l["content"] as? String) ?? ""
                    )
                }
                return DiffHunkItem(
                    header: (h["header"] as? String) ?? "@@ -\(idx + 1),1 +\(idx + 1),1 @@",
                    heading: h["heading"] as? String,
                    oldStart: (h["oldStart"] as? Int) ?? 1,
                    oldCount: (h["oldCount"] as? Int) ?? lines.count,
                    newStart: (h["newStart"] as? Int) ?? 1,
                    newCount: (h["newCount"] as? Int) ?? lines.count,
                    lines: lines
                )
            }
            let statusStr = ((f["status"] as? String) ?? (f["changeType"] as? String) ?? "modified").lowercased()
            let status: DiffFileStatus = switch statusStr {
            case "added", "new": .added
            case "deleted": .deleted
            case "renamed", "rename-pure", "rename-changed": .renamed
            case "binary": .binary
            default: .modified
            }
            let summary = DiffFileSummaryItem(
                path: path,
                oldPath: f["oldPath"] as? String,
                status: status,
                additions: (f["additions"] as? Int) ?? 0,
                deletions: (f["deletions"] as? Int) ?? 0,
                isBinary: (f["isBinary"] as? Bool) ?? (status == .binary),
                isTruncated: (f["truncated"] as? Bool) ?? false
            )
            return DiffFileDetail(summary: summary, truncationReason: f["truncationReason"] as? String, hunks: hunks)
        }
        let withheld: [PullRequestWithheldFileInfo] = ((container["withheldFiles"] as? [[String: Any]]) ?? []).compactMap { w in
            guard let path = w["path"] as? String else { return nil }
            return PullRequestWithheldFileInfo(
                path: path,
                additions: (w["additions"] as? Int) ?? 0,
                deletions: (w["deletions"] as? Int) ?? 0,
                revision: w["revision"] as? String
            )
        }
        return PullRequestDiffPage(
            headSha: (container["headSha"] as? String) ?? "",
            files: files,
            withheldFiles: withheld,
            nextCursor: (container["nextCursor"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            truncationNotice: container["truncationNotice"] as? String
        )
    }

    static func parseThreadLinkedPullRequests(
        _ root: [String: Any],
        environmentID: String,
        projectID: String
    ) -> [ThreadLinkedPullRequestRecord] {
        let container = (root["threadPullRequest"] as? [String: Any]) ?? root
        let arr: [[String: Any]] = {
            if let list = container["linkedPullRequests"] as? [[String: Any]] { return list }
            if let list = container["pullRequests"] as? [[String: Any]] { return list }
            if let single = container["pullRequest"] as? [String: Any] { return [single] }
            return []
        }()
        return arr.compactMap { row in
            guard let url = row["url"] as? String, !url.isEmpty else { return nil }
            let stateRaw = (row["state"] as? String)?.lowercased()
            let state: PrState? = stateRaw.flatMap { s in
                switch s {
                case "merged": .merged
                case "closed": .closed
                case "draft": .draft
                case "open": .open
                default: nil
                }
            }
            return ThreadLinkedPullRequestRecord(
                environmentId: environmentID,
                projectId: (row["projectId"] as? String) ?? projectID,
                repository: (row["repository"] as? String) ?? "",
                number: (row["number"] as? Int) ?? 0,
                host: row["host"] as? String,
                url: url,
                title: row["title"] as? String,
                state: state,
                isDraft: (row["isDraft"] as? Bool) ?? false,
                additions: (row["additions"] as? Int) ?? 0,
                deletions: (row["deletions"] as? Int) ?? 0,
                source: (row["source"] as? String) ?? "manual",
                isWatching: (row["isWatching"] as? Bool) ?? (row["watching"] as? Bool) ?? false
            )
        }
    }

    private static func parseReactions(_ arr: [[String: Any]]?) -> [PullRequestReactionSummary] {
        (arr ?? []).compactMap { r in
            guard let contentRaw = r["content"] as? String,
                  let kind = PullRequestReactionKind(rawValue: contentRaw) else { return nil }
            return PullRequestReactionSummary(
                content: kind,
                count: (r["count"] as? Int) ?? 0,
                viewerHasReacted: (r["viewerHasReacted"] as? Bool) ?? false
            )
        }
    }
}
