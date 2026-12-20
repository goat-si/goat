import Foundation

/// Pure JSON -> Swift model decoders for `LiveGoatCoreClient+PullRequestsV2.swift`,
/// aligned 1:1 with `crates/goat2-contracts/src/{forge,forge_pr,forge_pr_write}.rs`.
extension LiveGoatCoreClient {
    static func parseWireTimestampMs(_ dict: [String: Any], msKey: String, rfcKey: String) -> UInt64 {
        if let ms = LiveGoatCoreClientProjections.uint64Value(dict[msKey]), ms > 0 {
            return ms
        }
        if let rfc = dict[rfcKey] as? String, !rfc.isEmpty,
           let date = LiveThreadRuntimeStore.parseRFC3339(rfc) {
            return UInt64(max(0, date.timeIntervalSince1970 * 1000.0))
        }
        return 0
    }

    static func parsePullRequestListResponse(
        _ root: [String: Any],
        environmentID: String,
        environmentLabel: String,
        defaultProjectID: String,
        defaultProjectName: String? = nil
    ) -> (items: [PullRequestListEntry], nextCursor: String?) {
        let container = (root["pullRequestList"] as? [String: Any]) ?? root
        let arr = (container["items"] as? [[String: Any]])
            ?? (container["pullRequests"] as? [[String: Any]])
            ?? []
        let items = arr.compactMap {
            parsePullRequestEntry(
                $0,
                environmentID: environmentID,
                environmentLabel: environmentLabel,
                defaultProjectID: defaultProjectID,
                defaultProjectName: defaultProjectName
            )
        }
        // `PullRequestListResult.nextCursor` is a structured JSON object (`PullRequestListCursor`);
        // serialize it to compact JSON so `loadPullRequestList` round-trips it cleanly as an object.
        let nextCursor: String? = {
            if let cursorObj = container["nextCursor"] as? [String: Any], !cursorObj.isEmpty {
                return LiveGoatCoreClientProjections.encodeJSON(cursorObj)
            }
            if let cursorStr = container["nextCursor"] as? String, !cursorStr.isEmpty {
                return cursorStr
            }
            return nil
        }()
        return (items, nextCursor)
    }

    static func parsePullRequestEntry(
        _ dict: [String: Any],
        environmentID: String,
        environmentLabel: String,
        defaultProjectID: String,
        defaultProjectName: String? = nil,
        overrideHeadSha: String? = nil,
        overrideCanWrite: Bool? = nil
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
        let author = parseActor(dict["author"])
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
        let resolvedHeadSha = (overrideHeadSha?.isEmpty == false ? overrideHeadSha : nil)
            ?? (dict["headSha"] as? String)
            ?? ""
        let createdAtMs = parseWireTimestampMs(dict, msKey: "createdAtMs", rfcKey: "createdAt")
        let updatedAtMs = {
            let u = parseWireTimestampMs(dict, msKey: "updatedAtMs", rfcKey: "updatedAt")
            return u > 0 ? u : parseWireTimestampMs(dict, msKey: "syncedAtMs", rfcKey: "syncedAt")
        }()
        return PullRequestListEntry(
            environmentId: environmentID,
            environmentLabel: environmentLabel,
            projectId: (dict["projectId"] as? String) ?? defaultProjectID,
            projectName: (dict["projectName"] as? String) ?? defaultProjectName,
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
            headSha: resolvedHeadSha,
            labels: labels,
            checksState: checksState,
            reviewDecision: reviewDecision,
            viewerReviewRequested: (dict["viewerReviewRequested"] as? Bool) ?? false,
            viewerIsAuthor: (dict["viewerIsAuthor"] as? Bool) ?? false,
            additions: (dict["additions"] as? Int) ?? 0,
            deletions: (dict["deletions"] as? Int) ?? 0,
            changedFiles: (dict["changedFiles"] as? Int) ?? 0,
            stack: stack,
            createdAtMs: createdAtMs,
            updatedAtMs: updatedAtMs,
            canWrite: overrideCanWrite ?? (dict["canWrite"] as? Bool) ?? true
        )
    }

    static func parsePullRequestDetailRecord(
        _ root: [String: Any],
        target: GoatPullRequestTarget,
        environmentLabel: String,
        capabilitiesRoot: [String: Any]? = nil,
        scopeCanWrite: Bool = true,
        scopeCanWatch: Bool = true
    ) -> PullRequestDetailRecord {
        let detailObj = (root["pullRequestDetail"] as? [String: Any])
            ?? (root["pullRequest"] as? [String: Any])
            ?? root
        // `PullRequestDetail` (`crates/goat2-contracts/src/forge.rs:384-510`) nests `PullRequestSummary` inside `summary`.
        let summaryObj = (detailObj["summary"] as? [String: Any]) ?? detailObj
        let detailHeadSha = detailObj["headSha"] as? String
        let rawEntryCanWrite = (summaryObj["canWrite"] as? Bool) ?? (detailObj["canWrite"] as? Bool) ?? true
        let parsedCaps = parsePullRequestCapabilities(
            capabilitiesRoot,
            fallbackEntryCanWrite: rawEntryCanWrite,
            scopeCanWrite: scopeCanWrite,
            scopeCanWatch: scopeCanWatch
        )
        let entry = parsePullRequestEntry(
            summaryObj,
            environmentID: target.environmentId,
            environmentLabel: environmentLabel,
            defaultProjectID: target.projectId,
            overrideHeadSha: detailHeadSha,
            overrideCanWrite: parsedCaps.capabilities.canWrite
        ) ?? PullRequestListEntry(
            environmentId: target.environmentId,
            environmentLabel: environmentLabel,
            projectId: target.projectId,
            repository: target.repository,
            number: target.number,
            host: target.host,
            title: (summaryObj["title"] as? String) ?? (detailObj["title"] as? String) ?? "PR #\(target.number)",
            url: target.navigationUrl ?? "https://github.com/\(target.repository)/pull/\(target.number)",
            state: .open,
            headBranch: "",
            baseBranch: "",
            headSha: detailHeadSha ?? "",
            canWrite: parsedCaps.capabilities.canWrite
        )
        // `PullRequestCheck` (`forge.rs:582-621`) uses a single `status` enum:
        // `pending | action-required | success | failure | skipped | neutral | cancelled`.
        let checks: [PrCheckRunItem] = ((detailObj["checks"] as? [[String: Any]]) ?? []).enumerated().map { idx, c in
            let wireStatus = ((c["status"] as? String) ?? "neutral").lowercased()
            let (status, conclusion): (PrCheckStatus, PrCheckConclusion) = {
                if let explicitConc = (c["conclusion"] as? String)?.lowercased(),
                   let parsedConc = PrCheckConclusion(rawValue: explicitConc) {
                    return (PrCheckStatus(rawValue: wireStatus) ?? .completed, parsedConc)
                }
                switch wireStatus {
                case "pending", "queued", "in_progress":
                    return (.inProgress, .pending)
                case "success":
                    return (.completed, .success)
                case "failure", "action-required":
                    return (.completed, .failure)
                case "cancelled", "canceled":
                    return (.completed, .cancelled)
                case "skipped":
                    return (.completed, .skipped)
                default:
                    return (.completed, .neutral)
                }
            }()
            return PrCheckRunItem(
                checkID: (c["id"] as? String) ?? (c["checkId"] as? String) ?? "chk-\(idx)",
                name: (c["name"] as? String) ?? "Check \(idx + 1)",
                status: status,
                conclusion: conclusion,
                detailsURL: (c["url"] as? String) ?? (c["detailsUrl"] as? String),
                updatedAtMs: parseWireTimestampMs(c, msKey: "updatedAtMs", rfcKey: "updatedAt")
            )
        }
        let reviewers: [PullRequestReviewerEntry] = ((detailObj["reviewers"] as? [[String: Any]]) ?? []).compactMap { r in
            guard let login = (r["login"] as? String) ?? (r["id"] as? String), !login.isEmpty else { return nil }
            let kindRaw = ((r["kind"] as? String) ?? "").lowercased()
            return PullRequestReviewerEntry(
                id: (r["id"] as? String) ?? login,
                login: login,
                name: r["name"] as? String,
                avatarUrl: r["avatarUrl"] as? String,
                isTeam: (r["isTeam"] as? Bool) ?? (kindRaw == "team"),
                reviewState: r["reviewState"] as? String,
                isOutdated: (r["isOutdated"] as? Bool) ?? false,
                isRequested: (r["isRequested"] as? Bool) ?? false
            )
        }
        let reactions = parseReactions(detailObj["reactions"] as? [[String: Any]])
        let autoMergeMethod = parseMergeMethod(detailObj["autoMergeMethod"] as? String)
            ?? parsedCaps.autoMergeMethod
        return PullRequestDetailRecord(
            entry: entry,
            body: (detailObj["body"] as? String) ?? "",
            checks: checks,
            checksUrl: detailObj["checksUrl"] as? String,
            reviewers: reviewers,
            maintainerCanModify: (detailObj["maintainerCanModify"] as? Bool) ?? false,
            autoMergeMethod: autoMergeMethod,
            mergeBlockedReason: detailObj["mergeBlockedReason"] as? String,
            behindBy: (detailObj["behindBy"] as? Int) ?? 0,
            reactions: reactions,
            capabilities: parsedCaps.capabilities,
            isConnected: true
        )
    }

    /// Parses `CommandValue.pullRequestCapabilities` (`PullRequestPermissionsResult` in
    /// `crates/goat2-contracts/src/forge_pr_write.rs:297-332`). Intersects host capabilities with
    /// viewer permissions and device write scope, and always disables unsupported mobile WS stubs
    /// (`supportsStackActions`, `reviewGuidesEnabled`, `canGenerateReviewGuide`).
    static func parsePullRequestCapabilities(
        _ root: [String: Any]?,
        fallbackEntryCanWrite: Bool,
        scopeCanWrite: Bool,
        scopeCanWatch: Bool = true
    ) -> (capabilities: PullRequestCapabilities, autoMergeMethod: PrMergeMethod?) {
        let baseWrite = scopeCanWrite && fallbackEntryCanWrite
        guard let root,
              let container = (root["pullRequestCapabilities"] as? [String: Any])
                  ?? (root["capabilities"] != nil ? root : nil),
              let capsObj = container["capabilities"] as? [String: Any] else {
            // Host did not return `pull_request_capabilities`; fail closed on unsupported stubs
            // and unverified privileged actions while respecting device write scope.
            let fallbackReview = PRReviewPermissions(
                verdicts: baseWrite ? ReviewVerdict.allCases : [],
                canInlineComment: baseWrite,
                canReply: baseWrite,
                canResolve: baseWrite
            )
            return (
                PullRequestCapabilities(
                    reviewGuidesEnabled: false,
                    canGenerateReviewGuide: false,
                    canWrite: baseWrite,
                    canWatch: scopeCanWatch,
                    supportsStackActions: false,
                    canApproveWorkflows: false,
                    waitingWorkflowsCount: 0,
                    reviewPermissions: fallbackReview
                ),
                nil
            )
        }

        let viewerObj = container["viewerPermissions"] as? [String: Any]
        let hostActions = Set(((capsObj["actions"] as? [String]) ?? []).map { $0.lowercased() })
        let viewerActions = viewerObj.flatMap { $0["actions"] as? [String] }.map { Set($0.map { $0.lowercased() }) }
        let effectiveActions = viewerActions.map { hostActions.intersection($0) } ?? hostActions

        let hostMergeMethods: [PrMergeMethod] = ((capsObj["mergeMethods"] as? [String]) ?? [])
            .compactMap { parseMergeMethod($0) }
        let allowedMergeMethods = hostMergeMethods.isEmpty ? [.squash, .merge, .rebase] : hostMergeMethods

        let hostUpdateMethods = (capsObj["updateMethods"] as? [String]) ?? []
        let viewerUpdateMethods = viewerObj?["updateMethods"] as? [String]
        let allowedUpdateMethods: [String] = {
            guard let viewerUpdateMethods else { return hostUpdateMethods }
            let viewerSet = Set(viewerUpdateMethods.map { $0.lowercased() })
            return hostUpdateMethods.filter { viewerSet.contains($0.lowercased()) }
        }()

        let reviewObj = capsObj["review"] as? [String: Any]
        let hostVerdicts = ((reviewObj?["verdicts"] as? [String]) ?? []).compactMap { parseReviewVerdict($0) }
        let viewerVerdicts = (viewerObj?["verdicts"] as? [String]).map { $0.compactMap { parseReviewVerdict($0) } }
        let effectiveVerdicts: [ReviewVerdict] = {
            guard scopeCanWrite else { return [] }
            if let viewerVerdicts {
                let hostSet = Set(hostVerdicts)
                return viewerVerdicts.filter { hostSet.contains($0) }
            }
            return hostVerdicts
        }()

        let hostComment = (capsObj["comment"] as? Bool) ?? false
        let viewerComment = (viewerObj?["comment"] as? Bool) ?? true
        let canComment = scopeCanWrite && hostComment && viewerComment

        let hostLabels = (capsObj["labels"] as? Bool) ?? false
        let viewerLabels = (viewerObj?["labels"] as? Bool) ?? true
        let canLabels = scopeCanWrite && hostLabels && viewerLabels

        let reviewersObj = capsObj["reviewers"] as? [String: Any]
        let hostRequestReviewers = (reviewersObj?["request"] as? Bool) ?? false
        let viewerRequestReviewers = (viewerObj?["requestReviewers"] as? Bool) ?? true
        let canRequestReviewers = scopeCanWrite && hostRequestReviewers && viewerRequestReviewers

        let editObj = capsObj["edit"] as? [String: Any]
        let hostEditCR = (editObj?["changeRequest"] as? Bool) ?? false
        let viewerEditCR = (viewerObj?["editChangeRequest"] as? Bool) ?? true
        let canEditCR = scopeCanWrite && hostEditCR && viewerEditCR

        let hostMaintainerEdits = (editObj?["maintainerEdits"] as? Bool) ?? false
        let viewerMaintainerEdits = (viewerObj?["maintainerEdits"] as? Bool) ?? true
        let canEditMaintainer = scopeCanWrite && hostMaintainerEdits && viewerMaintainerEdits

        let hostResolve = (reviewObj?["resolve"] as? Bool) ?? false
        let viewerResolve = (viewerObj?["resolve"] as? Bool) ?? true
        let canResolve = scopeCanWrite && hostResolve && viewerResolve

        let hostReply = (reviewObj?["reply"] as? Bool) ?? false
        let canReply = scopeCanWrite && hostReply && viewerComment
        let canInlineComment = scopeCanWrite && ((reviewObj?["inlineComment"] as? Bool) ?? false) && !effectiveVerdicts.isEmpty

        let waitingWorkflows = (container["workflowApprovalsRequired"] as? Int)
            ?? Int(LiveGoatCoreClientProjections.uint64Value(container["workflowApprovalsRequired"]) ?? 0)
        let canApproveWorkflows = scopeCanWrite && effectiveActions.contains("approve-workflows")
        let canAutoMerge = scopeCanWrite
            && (effectiveActions.contains("enable-auto-merge") || (container["autoMergeEnabled"] as? Bool) == true)

        let autoMergeMethod: PrMergeMethod? = {
            if (container["autoMergeEnabled"] as? Bool) == false { return nil }
            return parseMergeMethod(container["autoMergeMethod"] as? String)
        }()

        let hasAnyWritePerm = !effectiveActions.isEmpty
            || canComment
            || canLabels
            || canRequestReviewers
            || canEditCR
            || canResolve
            || !effectiveVerdicts.isEmpty
        let effectiveCanWrite = scopeCanWrite && (viewerObj != nil ? hasAnyWritePerm : fallbackEntryCanWrite)

        let viewedFilesMode = ((capsObj["viewedFiles"] as? String) ?? "").lowercased()
        let canToggleViewed = scopeCanWrite && !viewedFilesMode.isEmpty && viewedFilesMode != "none" && viewedFilesMode != "off"

        let capabilities = PullRequestCapabilities(
            diff: (capsObj["diff"] as? Bool) ?? true,
            comment: canComment,
            labels: canLabels,
            requestReviewers: canRequestReviewers,
            listReviewerCandidates: (reviewersObj?["listCandidates"] as? Bool) ?? false,
            searchReviewerCandidates: (reviewersObj?["searchCandidates"] as? Bool) ?? false,
            deleteBranch: scopeCanWrite && ((capsObj["deleteBranch"] as? Bool) ?? false) && effectiveActions.contains("delete-branch"),
            maintainerCanModify: hostMaintainerEdits,
            mentions: (capsObj["mentions"] as? Bool) ?? true,
            referenceSigils: (capsObj["referenceSigils"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? ["#"],
            allowedMergeMethods: allowedMergeMethods,
            allowedUpdateMethods: allowedUpdateMethods,
            autoMerge: canAutoMerge,
            reviewGuidesEnabled: false,
            canGenerateReviewGuide: false,
            canEditChangeRequest: canEditCR,
            canEditMaintainerEdits: canEditMaintainer,
            canReact: scopeCanWrite && ((capsObj["reactions"] as? Bool) ?? false),
            canWrite: effectiveCanWrite,
            canWatch: scopeCanWatch,
            supportsStackActions: false,
            canApproveWorkflows: canApproveWorkflows,
            waitingWorkflowsCount: max(0, waitingWorkflows),
            canToggleFilesViewed: canToggleViewed,
            reviewPermissions: PRReviewPermissions(
                verdicts: effectiveVerdicts,
                canInlineComment: canInlineComment,
                canReply: canReply,
                canResolve: canResolve
            )
        )
        return (capabilities, autoMergeMethod)
    }

    private static func parseMergeMethod(_ wire: String?) -> PrMergeMethod? {
        switch wire?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "squash": return .squash
        case "merge": return .merge
        case "rebase": return .rebase
        default: return nil
        }
    }

    private static func parseReviewVerdict(_ wire: String) -> ReviewVerdict? {
        switch wire.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "comment": return .comment
        case "approve": return .approve
        case "request-changes", "request_changes": return .requestChanges
        default: return nil
        }
    }

    static func parsePullRequestCheckLog(_ root: [String: Any]) -> PullRequestCheckLogResult {
        let container = (root["pullRequestCheckLog"] as? [String: Any]) ?? root
        let log = (container["log"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let detail = (container["detail"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        return PullRequestCheckLogResult(log: log, detail: detail)
    }

    /// Encodes `PullRequestDiffRevision` (`{ baseSha, headSha }`) as a compact JSON string so
    /// `PullRequestWithheldFileInfo.revision` carries both SHAs cleanly across routes.
    static func encodePullRequestDiffRevision(baseSha: String?, headSha: String?) -> String? {
        guard let base = baseSha?.trimmingCharacters(in: .whitespacesAndNewlines), !base.isEmpty,
              let head = headSha?.trimmingCharacters(in: .whitespacesAndNewlines), !head.isEmpty else {
            return nil
        }
        return LiveGoatCoreClientProjections.encodeJSON(["baseSha": base, "headSha": head])
    }

    /// Decodes a serialized `PullRequestDiffRevision` JSON string into a wire dictionary
    /// (`{ "baseSha": ..., "headSha": ... }`). Returns `nil` for bare SHA strings so callers
    /// never send an invalid `String` for `ClientFrame::PullRequestDiff.revision`.
    static func parsePullRequestDiffRevisionObject(_ raw: String?) -> [String: String]? {
        guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              raw.hasPrefix("{"),
              let obj = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let base = (obj["baseSha"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !base.isEmpty,
              let head = (obj["headSha"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !head.isEmpty else {
            return nil
        }
        return ["baseSha": base, "headSha": head]
    }

    static func parsePullRequestActivityRecord(_ root: [String: Any]) -> PullRequestActivityRecord {
        let container = (root["pullRequestTimeline"] as? [String: Any]) ?? root
        let rawComments = (container["comments"] as? [[String: Any]]) ?? []
        let comments: [PullRequestActivityComment] = rawComments.compactMap { c in
            guard let id = c["id"] as? String else { return nil }
            let kindRaw = ((c["kind"] as? String) ?? "").lowercased()
            let kind: PullRequestCommentKind = switch kindRaw {
            case "review-comment": .reviewComment
            case "review", "review-summary": .reviewSummary
            default: .issueComment
            }
            return PullRequestActivityComment(
                id: id,
                kind: kind,
                author: parseActor(c["author"]),
                body: (c["body"] as? String) ?? "",
                path: c["path"] as? String,
                reviewState: c["reviewState"] as? String,
                createdAtMs: parseWireTimestampMs(c, msKey: "createdAtMs", rfcKey: "createdAt"),
                canEdit: (c["canEdit"] as? Bool) ?? false,
                reactions: parseReactions(c["reactions"] as? [[String: Any]])
            )
        }
        let rawThreads = (container["reviewThreads"] as? [[String: Any]])
            ?? (container["discussions"] as? [[String: Any]])
            ?? []
        let discussions: [PullRequestActivityThread] = rawThreads.compactMap { t in
            guard let id = t["id"] as? String else { return nil }
            let thread = parseReviewThread(t, fallbackID: id, fallbackResolved: false)
            let starter = parseActor(t["starter"])
                ?? ((t["comments"] as? [[String: Any]])?.first.flatMap { parseActor($0["author"]) })
            let createdAtMs: UInt64 = {
                let direct = parseWireTimestampMs(t, msKey: "createdAtMs", rfcKey: "createdAt")
                if direct > 0 { return direct }
                return thread.comments.first?.createdAtMs ?? 0
            }()
            return PullRequestActivityThread(
                id: id,
                thread: thread,
                starter: starter,
                createdAtMs: createdAtMs,
                nextCommentsCursor: t["nextCommentsCursor"] as? String
            )
        }
        let rawCommits = (container["commits"] as? [[String: Any]]) ?? []
        let commits: [PullRequestActivityCommit] = rawCommits.compactMap { cm in
            guard let oid = (cm["oid"] as? String) ?? (cm["sha"] as? String) else { return nil }
            // `PullRequestCommit` (`forge_pr.rs:344-367`) uses `authors: Vec<PullRequestActivityActor>` and `committedDate: String`.
            let author = ((cm["authors"] as? [[String: Any]])?.first.flatMap { parseActor($0) })
                ?? parseActor(cm["author"])
            return PullRequestActivityCommit(
                oid: oid,
                messageHeadline: (cm["messageHeadline"] as? String) ?? (cm["message"] as? String) ?? "",
                author: author,
                committedAtMs: parseWireTimestampMs(cm, msKey: "committedAtMs", rfcKey: "committedDate")
            )
        }
        // `PullRequestActivity` (`forge_pr.rs:372-415`) uses `reactions` and `commentsTruncated`.
        let reactions = parseReactions((container["reactions"] as? [[String: Any]]) ?? (container["prReactions"] as? [[String: Any]]))
        let truncated = (container["commentsTruncated"] as? Bool) ?? (container["truncated"] as? Bool) ?? false
        return PullRequestActivityRecord(
            comments: comments,
            discussions: discussions,
            commits: commits,
            prReactions: reactions,
            truncated: truncated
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
                createdAtMs: parseWireTimestampMs(c, msKey: "createdAtMs", rfcKey: "createdAt")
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

    /// Parses `PullRequestDiffResult` (`crates/goat2-contracts/src/forge_pr.rs:513-549`):
    /// `{ patch: String, truncated, nextCursor, omittedFileStats, revision: { baseSha, headSha }, withheldFilesReadable }`.
    static func parsePullRequestDiffPage(_ root: [String: Any]) -> PullRequestDiffPage {
        let container = (root["pullRequestDiff"] as? [String: Any]) ?? root
        let revisionObj = container["revision"] as? [String: Any]
        let baseSha = (revisionObj?["baseSha"] as? String) ?? (container["baseSha"] as? String)
        let headSha = (revisionObj?["headSha"] as? String)
            ?? (container["headSha"] as? String)
            ?? ""
        let pageRevisionJSON = encodePullRequestDiffRevision(baseSha: baseSha, headSha: headSha)

        var files: [DiffFileDetail] = []
        if let patchString = container["patch"] as? String, !patchString.isEmpty {
            files = parseUnifiedDiffPatch(patchString)
        } else if let rawFiles = container["files"] as? [[String: Any]] {
            files = rawFiles.compactMap { f in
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
        }

        // `PullRequestDiffResult.omittedFileStats` reports withheld files (`{ path, additions, deletions }`).
        let rawWithheld = (container["omittedFileStats"] as? [[String: Any]])
            ?? (container["withheldFiles"] as? [[String: Any]])
            ?? []
        let withheld: [PullRequestWithheldFileInfo] = rawWithheld.compactMap { w in
            guard let path = w["path"] as? String, !path.isEmpty else { return nil }
            let adds = (w["additions"] as? Int) ?? (w["additions"] as? Double).map(Int.init) ?? 0
            let dels = (w["deletions"] as? Int) ?? (w["deletions"] as? Double).map(Int.init) ?? 0
            let entryRevisionJSON: String? = {
                if let revDict = w["revision"] as? [String: Any] {
                    return encodePullRequestDiffRevision(
                        baseSha: revDict["baseSha"] as? String,
                        headSha: revDict["headSha"] as? String
                    )
                }
                if let revStr = w["revision"] as? String,
                   let parsed = parsePullRequestDiffRevisionObject(revStr) {
                    return encodePullRequestDiffRevision(baseSha: parsed["baseSha"], headSha: parsed["headSha"])
                }
                return pageRevisionJSON
            }()
            return PullRequestWithheldFileInfo(
                path: path,
                additions: adds,
                deletions: dels,
                revision: entryRevisionJSON
            )
        }
        let truncated = (container["truncated"] as? Bool) ?? false
        let truncationNotice = (container["truncationNotice"] as? String)
            ?? (truncated ? "Diff truncated — load more to view remaining files." : nil)
        return PullRequestDiffPage(
            headSha: headSha,
            files: files,
            withheldFiles: withheld,
            nextCursor: (container["nextCursor"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            truncationNotice: truncationNotice
        )
    }

    /// Parses a standard Git unified diff string (`diff --git a/... b/...`, `@@ -o,c +n,c @@`) into `[DiffFileDetail]`.
    static func parseUnifiedDiffPatch(_ patch: String) -> [DiffFileDetail] {
        let rawLines = patch.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var results: [DiffFileDetail] = []

        var currentOldPath: String?
        var currentNewPath: String?
        var currentStatus: DiffFileStatus = .modified
        var currentIsBinary = false
        var currentHunks: [DiffHunkItem] = []
        var currentAdds = 0
        var currentDels = 0

        var activeHunkHeader: String?
        var activeHunkHeading: String?
        var activeOldStart = 1
        var activeOldCount = 0
        var activeNewStart = 1
        var activeNewCount = 0
        var activeOldCursor = 1
        var activeNewCursor = 1
        var activeLines: [DiffLineItem] = []

        func flushHunk() {
            guard let header = activeHunkHeader else { return }
            currentHunks.append(DiffHunkItem(
                header: header,
                heading: activeHunkHeading,
                oldStart: activeOldStart,
                oldCount: activeOldCount,
                newStart: activeNewStart,
                newCount: activeNewCount,
                lines: activeLines
            ))
            activeHunkHeader = nil
            activeHunkHeading = nil
            activeLines = []
        }

        func flushFile() {
            flushHunk()
            let resolvedPath: String? = {
                if let n = currentNewPath, !n.isEmpty, n != "/dev/null" { return n }
                if let o = currentOldPath, !o.isEmpty, o != "/dev/null" { return o }
                return nil
            }()
            guard let path = resolvedPath else { return }
            let oldPath = (currentOldPath != nil && currentOldPath != path && currentOldPath != "/dev/null") ? currentOldPath : nil
            let summary = DiffFileSummaryItem(
                path: path,
                oldPath: oldPath,
                status: currentIsBinary ? .binary : currentStatus,
                additions: currentAdds,
                deletions: currentDels,
                isBinary: currentIsBinary,
                isTruncated: false
            )
            results.append(DiffFileDetail(summary: summary, hunks: currentHunks))
            currentOldPath = nil
            currentNewPath = nil
            currentStatus = .modified
            currentIsBinary = false
            currentHunks = []
            currentAdds = 0
            currentDels = 0
        }

        for line in rawLines {
            if line.hasPrefix("diff --git ") {
                flushFile()
                let rest = String(line.dropFirst("diff --git ".count))
                let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
                if parts.count == 2 {
                    currentOldPath = stripDiffPrefix(parts[0])
                    currentNewPath = stripDiffPrefix(parts[1])
                }
            } else if line.hasPrefix("new file mode") {
                currentStatus = .added
            } else if line.hasPrefix("deleted file mode") {
                currentStatus = .deleted
            } else if line.hasPrefix("rename from ") {
                currentStatus = .renamed
                currentOldPath = String(line.dropFirst("rename from ".count))
            } else if line.hasPrefix("rename to ") {
                currentStatus = .renamed
                currentNewPath = String(line.dropFirst("rename to ".count))
            } else if line.hasPrefix("Binary files ") || line == "GIT binary patch" {
                currentIsBinary = true
            } else if line.hasPrefix("--- ") {
                let raw = String(line.dropFirst(4))
                if raw == "/dev/null" {
                    currentStatus = .added
                } else {
                    currentOldPath = stripDiffPrefix(raw)
                }
            } else if line.hasPrefix("+++ ") {
                let raw = String(line.dropFirst(4))
                if raw == "/dev/null" {
                    currentStatus = .deleted
                } else {
                    currentNewPath = stripDiffPrefix(raw)
                }
            } else if line.hasPrefix("@@ ") {
                flushHunk()
                activeHunkHeader = line
                let parsed = parseHunkHeader(line)
                activeOldStart = parsed.oldStart
                activeOldCount = parsed.oldCount
                activeNewStart = parsed.newStart
                activeNewCount = parsed.newCount
                activeHunkHeading = parsed.heading
                activeOldCursor = parsed.oldStart
                activeNewCursor = parsed.newStart
            } else if activeHunkHeader != nil {
                if line.hasPrefix("+") {
                    currentAdds += 1
                    activeLines.append(DiffLineItem(
                        kind: .addition,
                        oldLine: nil,
                        newLine: activeNewCursor,
                        content: String(line.dropFirst())
                    ))
                    activeNewCursor += 1
                } else if line.hasPrefix("-") {
                    currentDels += 1
                    activeLines.append(DiffLineItem(
                        kind: .deletion,
                        oldLine: activeOldCursor,
                        newLine: nil,
                        content: String(line.dropFirst())
                    ))
                    activeOldCursor += 1
                } else if line.hasPrefix(" ") {
                    activeLines.append(DiffLineItem(
                        kind: .context,
                        oldLine: activeOldCursor,
                        newLine: activeNewCursor,
                        content: String(line.dropFirst())
                    ))
                    activeOldCursor += 1
                    activeNewCursor += 1
                } else if line.hasPrefix("\\ No newline") {
                    activeLines.append(DiffLineItem(kind: .noNewline, oldLine: nil, newLine: nil, content: line))
                }
            }
        }
        flushFile()
        return results
    }

    private static func stripDiffPrefix(_ raw: String) -> String {
        if raw.hasPrefix("a/") || raw.hasPrefix("b/") {
            return String(raw.dropFirst(2))
        }
        return raw
    }

    private static func parseHunkHeader(_ header: String) -> (oldStart: Int, oldCount: Int, newStart: Int, newCount: Int, heading: String?) {
        // Format: `@@ -oldStart,oldCount +newStart,newCount @@ optional heading`
        guard let endRange = header.range(of: " @@", range: header.index(header.startIndex, offsetBy: 3)..<header.endIndex) else {
            return (1, 0, 1, 0, nil)
        }
        let middle = String(header[header.index(header.startIndex, offsetBy: 3)..<endRange.lowerBound])
        let headingRaw = String(header[endRange.upperBound...]).trimmingCharacters(in: .whitespaces)
        let heading = headingRaw.isEmpty ? nil : headingRaw
        let tokens = middle.split(separator: " ")
        var oStart = 1, oCount = 1, nStart = 1, nCount = 1
        for tok in tokens {
            if tok.hasPrefix("-") {
                let nums = tok.dropFirst().split(separator: ",")
                oStart = nums.first.flatMap { Int($0) } ?? 1
                oCount = nums.count > 1 ? (Int(nums[1]) ?? 1) : 1
            } else if tok.hasPrefix("+") {
                let nums = tok.dropFirst().split(separator: ",")
                nStart = nums.first.flatMap { Int($0) } ?? 1
                nCount = nums.count > 1 ? (Int(nums[1]) ?? 1) : 1
            }
        }
        return (oStart, oCount, nStart, nCount, heading)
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

    private static func parseActor(_ raw: Any?) -> PullRequestActor? {
        if let a = raw as? [String: Any], let login = a["login"] as? String, !login.isEmpty {
            return PullRequestActor(
                login: login,
                name: a["name"] as? String,
                avatarUrl: a["avatarUrl"] as? String,
                isBot: (a["isBot"] as? Bool) ?? false
            )
        }
        if let login = raw as? String, !login.isEmpty {
            return PullRequestActor(login: login)
        }
        return nil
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
