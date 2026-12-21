import Foundation

/// Live RPC wiring and pure decoders for phone-allowed Forge Issues RPCs
/// (`issue_get`, `issue_search`, `issue_comments`, `issue_write`, `U-P1-1`).
extension LiveGoatCoreClient: ForgeIssuesClientProtocol {
    // MARK: - Pure Decoders

    static func parseForgeIssueActor(_ value: Any?) -> ForgeIssueActor? {
        guard let dict = value as? [String: Any],
              let login = dict["login"] as? String, !login.isEmpty else { return nil }
        return ForgeIssueActor(
            login: login,
            name: (dict["name"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            avatarUrl: (dict["avatarUrl"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        )
    }

    static func parseForgeIssueLabels(_ value: Any?) -> [ForgeIssueLabel] {
        guard let arr = value as? [[String: Any]] else { return [] }
        return arr.compactMap { row in
            guard let name = row["name"] as? String, !name.isEmpty else { return nil }
            let color = (row["color"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "6B7280"
            return ForgeIssueLabel(name: name, color: color)
        }
    }

    static func parseForgeIssueDetail(_ root: [String: Any]) throws -> ForgeIssueDetail {
        let obj = (root["issue"] as? [String: Any]) ?? root
        let number = (obj["number"] as? Int)
            ?? Int(LiveGoatCoreClientProjections.uint64Value(obj["number"]) ?? 0)
        guard number > 0,
              let repository = obj["repository"] as? String, !repository.isEmpty,
              let title = obj["title"] as? String else {
            throw GoatCoreError.rpcFailure(message: "Invalid issue response from host.")
        }
        let stateRaw = ((obj["state"] as? String) ?? "open").lowercased()
        let state: ForgeIssueState = stateRaw == "closed" ? .closed : .open
        let assignees = ((obj["assignees"] as? [[String: Any]]) ?? []).compactMap(parseForgeIssueActor)
        let commentCount = (obj["commentCount"] as? Int)
            ?? Int(LiveGoatCoreClientProjections.uint64Value(obj["commentCount"]) ?? 0)
        return ForgeIssueDetail(
            host: (obj["host"] as? String) ?? "github.com",
            repository: repository,
            number: number,
            url: (obj["url"] as? String) ?? "",
            title: title,
            state: state,
            stateReason: (obj["stateReason"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            body: (obj["body"] as? String) ?? "",
            commentCount: max(0, commentCount),
            author: parseForgeIssueActor(obj["author"]),
            labels: parseForgeIssueLabels(obj["labels"]),
            assignees: assignees,
            bodyTruncated: (obj["bodyTruncated"] as? Bool) ?? false
        )
    }

    static func parseForgeIssueSearchPage(_ root: [String: Any]) -> ForgeIssueSearchPage {
        let container = (root["issueSearch"] as? [String: Any]) ?? root
        let rawItems = (container["items"] as? [[String: Any]]) ?? []
        let items: [ForgeIssueListItem] = rawItems.compactMap { row in
            let number = (row["number"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(row["number"]) ?? 0)
            guard number > 0,
                  let repository = row["repository"] as? String, !repository.isEmpty,
                  let title = row["title"] as? String else { return nil }
            let stateRaw = ((row["state"] as? String) ?? "open").lowercased()
            let state: ForgeIssueState = stateRaw == "closed" ? .closed : .open
            let commentCount = (row["commentCount"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(row["commentCount"]) ?? 0)
            return ForgeIssueListItem(
                host: (row["host"] as? String) ?? "github.com",
                repository: repository,
                number: number,
                url: (row["url"] as? String) ?? "",
                title: title,
                state: state,
                stateReason: (row["stateReason"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                commentCount: max(0, commentCount),
                author: parseForgeIssueActor(row["author"]),
                labels: parseForgeIssueLabels(row["labels"]),
                assignees: ((row["assignees"] as? [[String: Any]]) ?? []).compactMap(parseForgeIssueActor),
                updatedAt: (row["updatedAt"] as? String) ?? ""
            )
        }
        let nextPage = (container["nextPage"] as? Int)
            ?? LiveGoatCoreClientProjections.uint64Value(container["nextPage"]).map(Int.init)
        let nextOffset = (container["nextOffset"] as? Int)
            ?? LiveGoatCoreClientProjections.uint64Value(container["nextOffset"]).map(Int.init)
        return ForgeIssueSearchPage(
            items: items,
            hasMore: (container["hasMore"] as? Bool) ?? false,
            incomplete: (container["incomplete"] as? Bool) ?? false,
            nextPage: nextPage,
            nextOffset: nextOffset
        )
    }

    static func parseForgeIssueCommentPage(_ root: [String: Any]) -> ForgeIssueCommentPage {
        let container = (root["issueComments"] as? [String: Any]) ?? root
        let rawItems = (container["items"] as? [[String: Any]]) ?? []
        let items: [ForgeIssueComment] = rawItems.compactMap { row in
            guard let id = LiveGoatCoreClientProjections.uint64Value(row["id"]) else { return nil }
            return ForgeIssueComment(
                id: id,
                url: (row["url"] as? String) ?? "",
                body: (row["body"] as? String) ?? "",
                createdAt: (row["createdAt"] as? String) ?? "",
                author: parseForgeIssueActor(row["author"]),
                truncated: (row["truncated"] as? Bool) ?? false
            )
        }
        let page = (container["page"] as? Int)
            ?? LiveGoatCoreClientProjections.uint64Value(container["page"]).map(Int.init)
        return ForgeIssueCommentPage(
            items: items,
            hasOlder: (container["hasOlder"] as? Bool) ?? false,
            page: page
        )
    }

    static func parseForgeIssueWriteResult(_ root: [String: Any]) throws -> ForgeIssueWriteResult {
        let container = (root["issueWrite"] as? [String: Any]) ?? root
        guard let kind = (container["kind"] as? String)?.lowercased() else {
            throw GoatCoreError.rpcFailure(message: "Invalid issue write response from host.")
        }
        switch kind {
        case "capabilities":
            let accountId = (container["accountId"] as? String) ?? ""
            return .capabilities(ForgeIssueWriteCapabilities(
                accountId: accountId,
                create: (container["create"] as? Bool) ?? false,
                comment: (container["comment"] as? Bool) ?? false,
                update: (container["update"] as? Bool) ?? false,
                close: (container["close"] as? Bool) ?? false,
                reopen: (container["reopen"] as? Bool) ?? false,
                metadata: (container["metadata"] as? Bool) ?? false
            ))
        case "candidates":
            return .candidates(ForgeIssueWriteCandidates(
                labels: (container["labels"] as? [String]) ?? [],
                assignees: (container["assignees"] as? [String]) ?? [],
                truncated: (container["truncated"] as? Bool) ?? false
            ))
        case "created":
            let number = (container["number"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(container["number"]) ?? 0)
            guard number > 0 else {
                throw GoatCoreError.rpcFailure(message: "Host returned invalid created issue number.")
            }
            return .created(ForgeIssueCreatedReceipt(
                number: number,
                url: (container["url"] as? String) ?? ""
            ))
        case "applied":
            return .applied
        default:
            throw GoatCoreError.rpcFailure(message: "Unsupported issue write result kind: \(kind)")
        }
    }

    // MARK: - Project Inventory

    public func availableIssueProjects() -> [ForgeIssueProjectOption] {
        let order = lock.withLock { machineOrder }
        var options: [ForgeIssueProjectOption] = []
        var seenRoots = Set<String>()
        for envID in order {
            let projects = frames.catalog.liveProjects(environmentID: envID)
                .filter { !$0.isArchived && $0.isGitRepository }
            for proj in projects {
                let root = proj.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !root.isEmpty, root != ".", seenRoots.insert("\(envID)::\(root)").inserted else { continue }
                let (host, repo) = Self.parseRepositoryIdentity(proj.repositoryIdentity)
                options.append(ForgeIssueProjectOption(
                    environmentId: envID,
                    projectId: proj.id,
                    title: proj.title,
                    workspaceRoot: root,
                    host: host,
                    repository: repo
                ))
            }
        }
        return options
    }

    static func parseRepositoryIdentity(_ identity: String?) -> (host: String, repository: String?) {
        guard let raw = identity?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return ("github.com", nil)
        }
        var cleaned = raw
        if cleaned.hasSuffix(".git") {
            cleaned = String(cleaned.dropLast(4))
        }
        // Handle SCP-style SSH remote: git@github.com:owner/repo
        if !cleaned.contains("://"), let atIdx = cleaned.firstIndex(of: "@"),
           let colonIdx = cleaned[atIdx...].firstIndex(of: ":") {
            let host = String(cleaned[cleaned.index(after: atIdx)..<colonIdx])
            let repo = String(cleaned[cleaned.index(after: colonIdx)...]).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if !host.isEmpty, repo.contains("/") {
                return (host, repo)
            }
        }
        // Handle URL-style remote: https://..., http://..., ssh://git@...
        if cleaned.contains("://"), let url = URL(string: cleaned), let host = url.host, !host.isEmpty {
            let repo = url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if repo.contains("/") {
                return (host, repo)
            }
        }
        let parts = cleaned.split(separator: "/").map(String.init)
        if parts.count >= 3, parts[0].contains(".") {
            return (parts[0], parts.dropFirst().joined(separator: "/"))
        }
        if parts.count == 2 {
            return ("github.com", "\(parts[0])/\(parts[1])")
        }
        return ("github.com", nil)
    }

    private static func stripControlChars(_ value: String) -> String {
        String(value.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) })
    }

    private static func clampIssueUTF16(_ value: String, maxUnits: Int) -> String {
        guard value.utf16.count > maxUnits else { return value }
        var end = value.startIndex
        var count = 0
        for ch in value {
            let len = ch.utf16.count
            if count + len > maxUnits { break }
            count += len
            end = value.index(after: end)
        }
        return String(value[..<end])
    }

    private static func sanitizeIssueNames(_ names: [String]?, maxUTF16: Int, maxCount: Int = 30) -> [String]? {
        guard let names else { return nil }
        var seen = Set<String>()
        var result: [String] = []
        for raw in names {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty,
                  trimmed.utf16.count <= maxUTF16,
                  !trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
                continue
            }
            if seen.insert(trimmed.lowercased()).inserted {
                result.append(trimmed)
                if result.count >= maxCount { break }
            }
        }
        return result
    }

    private static func requireExpectedAccountID(_ raw: String) throws -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              trimmed.utf16.count <= 512,
              !trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            throw GoatCoreError.rpcFailure(message: "Valid expectedAccountId is required for issue write operations.")
        }
        return trimmed
    }

    private static func issueWireObject(_ issue: ForgeIssueRef) -> [String: Any] {
        [
            "host": issue.host,
            "repository": issue.repository,
            "number": issue.number,
        ]
    }

    private func issuePanelContext(
        environmentID: String,
        threadID: String?
    ) throws -> (panel: PanelTransportContext, rawThreadID: String?) {
        let panel = try resolvePanelTransport(for: environmentID.isEmpty ? nil : environmentID)
        let rawThreadID = threadID
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : HostScopedThreadID.rawThreadID(from: $0) }
        if panel.remoteMachine != nil, rawThreadID == nil {
            throw GoatCoreError.rpcFailure(message: "Issues on a remote peer require an active thread on that machine.")
        }
        return (panel, rawThreadID)
    }

    // MARK: - Live RPCs

    public func searchForgeIssues(
        environmentID: String,
        cwd: String,
        input: ForgeIssueSearchInput,
        threadID: String? = nil
    ) async throws -> ForgeIssueSearchPage {
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let sanitizedQuery = Self.clampIssueUTF16(
            Self.stripControlChars(input.query).trimmingCharacters(in: .whitespacesAndNewlines),
            maxUnits: 256
        ).trimmingCharacters(in: .whitespacesAndNewlines)
        let sanitizedLabels = Self.sanitizeIssueNames(input.labels, maxUTF16: 100, maxCount: 10) ?? []
        var wireInput: [String: Any] = [
            "state": input.state.rawValue,
            "query": sanitizedQuery,
            "labels": sanitizedLabels,
            "assignedToMe": input.assignedToMe,
            "page": max(1, min(34, input.page)),
        ]
        if let offset = input.offset {
            wireInput["offset"] = max(0, min(29, offset))
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_search",
            payload: ["cwd": cwd, "input": wireInput],
            threadID: rawThreadID
        )
        return Self.parseForgeIssueSearchPage(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func loadForgeIssueDetail(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        threadID: String? = nil
    ) async throws -> ForgeIssueDetail {
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_get",
            payload: ["cwd": cwd, "issue": Self.issueWireObject(issue)],
            threadID: rawThreadID
        )
        return try Self.parseForgeIssueDetail(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func loadForgeIssueComments(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        page: Int,
        threadID: String? = nil
    ) async throws -> ForgeIssueCommentPage {
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let clampedPage = max(0, min(15_000, page))
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_comments",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(issue),
                "page": clampedPage,
            ],
            threadID: rawThreadID
        )
        return Self.parseForgeIssueCommentPage(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func loadForgeIssueWriteCapabilities(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        threadID: String? = nil
    ) async throws -> ForgeIssueWriteCapabilities {
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_write",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(issue),
                "input": ["kind": "capabilities"],
            ],
            threadID: rawThreadID
        )
        let result = try Self.parseForgeIssueWriteResult(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
        guard case .capabilities(let caps) = result else {
            throw GoatCoreError.rpcFailure(message: "Unexpected response for issue capabilities.")
        }
        return caps
    }

    public func loadForgeIssueWriteCandidates(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        query: String? = nil,
        threadID: String? = nil
    ) async throws -> ForgeIssueWriteCandidates {
        let accountID = try Self.requireExpectedAccountID(expectedAccountID)
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        var input: [String: Any] = ["kind": "candidates"]
        if let query {
            let cleaned = Self.clampIssueUTF16(
                Self.stripControlChars(query).trimmingCharacters(in: .whitespacesAndNewlines),
                maxUnits: 100
            ).trimmingCharacters(in: .whitespacesAndNewlines)
            if !cleaned.isEmpty {
                input["query"] = cleaned
            }
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_write",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(issue),
                "expectedAccountId": accountID,
                "input": input,
            ],
            threadID: rawThreadID
        )
        let result = try Self.parseForgeIssueWriteResult(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
        guard case .candidates(let candidates) = result else {
            throw GoatCoreError.rpcFailure(message: "Unexpected response for issue candidates.")
        }
        return candidates
    }

    public func createForgeIssue(
        environmentID: String,
        cwd: String,
        host: String,
        repository: String,
        expectedAccountID: String,
        title: String,
        body: String,
        labels: [String]? = nil,
        assignees: [String]? = nil,
        threadID: String? = nil
    ) async throws -> ForgeIssueCreatedReceipt {
        let accountID = try Self.requireExpectedAccountID(expectedAccountID)
        let clampedTitle = Self.clampIssueUTF16(title.trimmingCharacters(in: .whitespacesAndNewlines), maxUnits: 1024)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clampedTitle.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Issue title must not be empty.")
        }
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        var input: [String: Any] = [
            "kind": "create",
            "title": clampedTitle,
            "body": Self.clampIssueUTF16(body, maxUnits: 65_536),
        ]
        if let cleanLabels = Self.sanitizeIssueNames(labels, maxUTF16: 256), !cleanLabels.isEmpty {
            input["labels"] = cleanLabels
        }
        if let cleanAssignees = Self.sanitizeIssueNames(assignees, maxUTF16: 100), !cleanAssignees.isEmpty {
            input["assignees"] = cleanAssignees
        }
        // Rust `closed_issue_write` requires placeholder `issue.number = 1` for `kind: "create"`.
        let placeholderIssue = ForgeIssueRef(host: host, repository: repository, number: 1)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_write",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(placeholderIssue),
                "expectedAccountId": accountID,
                "input": input,
            ],
            threadID: rawThreadID
        )
        let result = try Self.parseForgeIssueWriteResult(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
        guard case .created(let receipt) = result else {
            throw GoatCoreError.rpcFailure(message: "Unexpected response when creating issue.")
        }
        return receipt
    }

    public func commentOnForgeIssue(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        body: String,
        threadID: String? = nil
    ) async throws {
        let accountID = try Self.requireExpectedAccountID(expectedAccountID)
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Comment body must not be empty.")
        }
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_write",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(issue),
                "expectedAccountId": accountID,
                "input": ["kind": "comment", "body": Self.clampIssueUTF16(body, maxUnits: 65_536)],
            ],
            threadID: rawThreadID
        )
        let result = try Self.parseForgeIssueWriteResult(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
        guard case .applied = result else {
            throw GoatCoreError.rpcFailure(message: "Unexpected response when posting issue comment.")
        }
    }

    public func updateForgeIssue(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        title: String? = nil,
        body: String? = nil,
        labels: [String]? = nil,
        assignees: [String]? = nil,
        threadID: String? = nil
    ) async throws {
        let accountID = try Self.requireExpectedAccountID(expectedAccountID)
        var input: [String: Any] = ["kind": "update"]
        if let title {
            let clampedTitle = Self.clampIssueUTF16(title.trimmingCharacters(in: .whitespacesAndNewlines), maxUnits: 1024)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !clampedTitle.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Issue title must not be empty.")
            }
            input["title"] = clampedTitle
        }
        if let body { input["body"] = Self.clampIssueUTF16(body, maxUnits: 65_536) }
        if let cleanLabels = Self.sanitizeIssueNames(labels, maxUTF16: 256) { input["labels"] = cleanLabels }
        if let cleanAssignees = Self.sanitizeIssueNames(assignees, maxUTF16: 100) { input["assignees"] = cleanAssignees }
        guard input.count > 1 else {
            throw GoatCoreError.rpcFailure(message: "No issue fields specified to update.")
        }
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_write",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(issue),
                "expectedAccountId": accountID,
                "input": input,
            ],
            threadID: rawThreadID
        )
        let result = try Self.parseForgeIssueWriteResult(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
        guard case .applied = result else {
            throw GoatCoreError.rpcFailure(message: "Unexpected response when updating issue.")
        }
    }

    public func setForgeIssueState(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        state: ForgeIssueState,
        stateReason: ForgeIssueStateReason? = nil,
        threadID: String? = nil
    ) async throws {
        let accountID = try Self.requireExpectedAccountID(expectedAccountID)
        // Enforce `crates/goat2-contracts/src/forge_issue_write.rs:285-296` state/reason matrix.
        if let reason = stateReason {
            let validPair = (state == .open && reason == .reopened)
                || (state == .closed && (reason == .completed || reason == .notPlanned))
            guard validPair else {
                throw GoatCoreError.rpcFailure(message: "Invalid issue state reason '\(reason.rawValue)' for state '\(state.rawValue)'.")
            }
        }
        var input: [String: Any] = [
            "kind": "state",
            "state": state.rawValue,
        ]
        if let stateReason {
            input["stateReason"] = stateReason.rawValue
        }
        let (panel, rawThreadID) = try issuePanelContext(environmentID: environmentID, threadID: threadID)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "issue_write",
            payload: [
                "cwd": cwd,
                "issue": Self.issueWireObject(issue),
                "expectedAccountId": accountID,
                "input": input,
            ],
            threadID: rawThreadID
        )
        let result = try Self.parseForgeIssueWriteResult(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
        guard case .applied = result else {
            throw GoatCoreError.rpcFailure(message: "Unexpected response when changing issue state.")
        }
    }
}

// MARK: - Forwarding Conformances

extension GoatCoreClientForwarding {
    private func forwardForgeIssues(_ operation: String, methodName: String) async throws -> any ForgeIssuesClientProtocol {
        guard let issues = try await forwardingTarget(operation: operation) as? any ForgeIssuesClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: methodName)
        }
        return issues
    }

    public func availableIssueProjects() -> [ForgeIssueProjectOption] {
        (readyForwardingTarget as? any ForgeIssuesClientProtocol)?.availableIssueProjects() ?? []
    }

    public func searchForgeIssues(environmentID: String, cwd: String, input: ForgeIssueSearchInput, threadID: String?) async throws -> ForgeIssueSearchPage {
        try await forwardForgeIssues("searching forge issues", methodName: "searchForgeIssues")
            .searchForgeIssues(environmentID: environmentID, cwd: cwd, input: input, threadID: threadID)
    }

    public func loadForgeIssueDetail(environmentID: String, cwd: String, issue: ForgeIssueRef, threadID: String?) async throws -> ForgeIssueDetail {
        try await forwardForgeIssues("loading forge issue", methodName: "loadForgeIssueDetail")
            .loadForgeIssueDetail(environmentID: environmentID, cwd: cwd, issue: issue, threadID: threadID)
    }

    public func loadForgeIssueComments(environmentID: String, cwd: String, issue: ForgeIssueRef, page: Int, threadID: String?) async throws -> ForgeIssueCommentPage {
        try await forwardForgeIssues("loading forge issue comments", methodName: "loadForgeIssueComments")
            .loadForgeIssueComments(environmentID: environmentID, cwd: cwd, issue: issue, page: page, threadID: threadID)
    }

    public func loadForgeIssueWriteCapabilities(environmentID: String, cwd: String, issue: ForgeIssueRef, threadID: String?) async throws -> ForgeIssueWriteCapabilities {
        try await forwardForgeIssues("loading issue capabilities", methodName: "loadForgeIssueWriteCapabilities")
            .loadForgeIssueWriteCapabilities(environmentID: environmentID, cwd: cwd, issue: issue, threadID: threadID)
    }

    public func loadForgeIssueWriteCandidates(environmentID: String, cwd: String, issue: ForgeIssueRef, expectedAccountID: String, query: String?, threadID: String?) async throws -> ForgeIssueWriteCandidates {
        try await forwardForgeIssues("loading issue candidates", methodName: "loadForgeIssueWriteCandidates")
            .loadForgeIssueWriteCandidates(environmentID: environmentID, cwd: cwd, issue: issue, expectedAccountID: expectedAccountID, query: query, threadID: threadID)
    }

    public func createForgeIssue(environmentID: String, cwd: String, host: String, repository: String, expectedAccountID: String, title: String, body: String, labels: [String]?, assignees: [String]?, threadID: String?) async throws -> ForgeIssueCreatedReceipt {
        try await forwardForgeIssues("creating forge issue", methodName: "createForgeIssue")
            .createForgeIssue(environmentID: environmentID, cwd: cwd, host: host, repository: repository, expectedAccountID: expectedAccountID, title: title, body: body, labels: labels, assignees: assignees, threadID: threadID)
    }

    public func commentOnForgeIssue(environmentID: String, cwd: String, issue: ForgeIssueRef, expectedAccountID: String, body: String, threadID: String?) async throws {
        try await forwardForgeIssues("commenting on forge issue", methodName: "commentOnForgeIssue")
            .commentOnForgeIssue(environmentID: environmentID, cwd: cwd, issue: issue, expectedAccountID: expectedAccountID, body: body, threadID: threadID)
    }

    public func updateForgeIssue(environmentID: String, cwd: String, issue: ForgeIssueRef, expectedAccountID: String, title: String?, body: String?, labels: [String]?, assignees: [String]?, threadID: String?) async throws {
        try await forwardForgeIssues("updating forge issue", methodName: "updateForgeIssue")
            .updateForgeIssue(environmentID: environmentID, cwd: cwd, issue: issue, expectedAccountID: expectedAccountID, title: title, body: body, labels: labels, assignees: assignees, threadID: threadID)
    }

    public func setForgeIssueState(environmentID: String, cwd: String, issue: ForgeIssueRef, expectedAccountID: String, state: ForgeIssueState, stateReason: ForgeIssueStateReason?, threadID: String?) async throws {
        try await forwardForgeIssues("updating forge issue state", methodName: "setForgeIssueState")
            .setForgeIssueState(environmentID: environmentID, cwd: cwd, issue: issue, expectedAccountID: expectedAccountID, state: state, stateReason: stateReason, threadID: threadID)
    }
}

extension CutoverGatedGoatCoreClient: ForgeIssuesClientProtocol {}
extension DeferredLiveGoatCoreClient: ForgeIssuesClientProtocol {}
