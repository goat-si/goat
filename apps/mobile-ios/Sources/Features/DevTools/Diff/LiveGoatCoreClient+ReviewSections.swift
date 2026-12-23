import Foundation

/// One vcs_diff answer (DiffList, crates/goat2-contracts/src/vcs.rs).
struct ThreadDiffList: Sendable {
    let scope: String?
    let state: String
    let message: String?
    let from: String?
    let to: String?
    let files: [ThreadReviewFileStat]
    let isCut: Bool
    let diffHash: String?
    let baseRef: String?
    let headRef: String?
    let runID: String?
    let turn: Int?
    let turns: [ThreadReviewTurnRef]
    let inlinePatch: String?

    init(root: [String: Any]) {
        let diff = (root["diff"] as? [String: Any]) ?? root
        scope = diff["scope"] as? String
        state = (diff["state"] as? String) ?? "ready"
        message = diff["message"] as? String
        from = diff["from"] as? String
        to = diff["to"] as? String
        isCut = (diff["truncated"] as? Bool) ?? false
        diffHash = diff["diffHash"] as? String
        baseRef = diff["baseRef"] as? String
        headRef = diff["headRef"] as? String
        runID = diff["runId"] as? String
        turn = diff["turn"] as? Int
        inlinePatch = diff["patch"] as? String
        files = ((diff["files"] as? [[String: Any]]) ?? []).compactMap { file in
            guard let path = (file["path"] as? String) ?? (file["newPath"] as? String), !path.isEmpty else { return nil }
            return ThreadReviewFileStat(
                path: path,
                additions: (file["additions"] as? Int) ?? (file["insertions"] as? Int) ?? 0,
                deletions: (file["deletions"] as? Int) ?? 0,
                previousPath: (file["previousPath"] as? String).flatMap { $0.isEmpty || $0 == path ? nil : $0 }
            )
        }
        turns = ((diff["turns"] as? [[String: Any]]) ?? []).compactMap { entry in
            // Turn 0 is the folder before the first run.
            guard let turn = entry["turn"] as? Int, turn > 0,
                  let runID = entry["runId"] as? String, !runID.isEmpty else { return nil }
            return ThreadReviewTurnRef(turn: turn, runID: runID, status: (entry["status"] as? String) ?? "ready",
                                       fileCount: (entry["files"] as? [String: Any])?["count"] as? Int)
        }
    }

    func requireReady(orElse fallback: @autoclosure () -> String) throws {
        guard state == "ready" else {
            throw GoatCoreError.rpcFailure(message: message.flatMap { $0.isEmpty ? nil : $0 } ?? fallback())
        }
    }
}

/// The patch of some files, ready to be joined to another one.
public struct ThreadReviewPatchPage: Sendable, Equatable {
    public let text: String
    public let isCut: Bool
    /// The asked files the host answered in full.
    public let completePaths: Set<String>

    /// The host ends a patch over its limit with a [truncated] line. The last file before it is incomplete, so it is
    /// dropped: joined to another patch it would swallow that patch's first file.
    init(patch: String, truncated: Bool, asked: [ThreadReviewFileStat]) {
        let marker = patch.range(of: #"(?:(?:\r?\n){1,2}|^)\[truncated\]\s*$"#, options: .regularExpression)
        isCut = truncated || marker != nil
        var body = marker.map { String(patch[..<$0.lowerBound]) } ?? patch
        guard isCut else {
            text = Self.endingInNewline(body)
            completePaths = Set(asked.map(\.path))
            return
        }
        if let last = body.range(of: "\ndiff --git ", options: .backwards) {
            body = String(body[..<last.lowerBound])
        } else {
            body = ""
        }
        text = Self.endingInNewline(body)
        let answered = Set(ThreadReviewPatchIndex(diff: text).files.flatMap(\.displayPaths))
        completePaths = Set(asked.map(\.path)).intersection(answered)
    }

    private static func endingInNewline(_ text: String) -> String {
        text.isEmpty || text.hasSuffix("\n") ? text : text + "\n"
    }
}

extension ThreadReviewSectionPayload {
    static let changesID = ThreadReviewSelectionStore.defaultChangesSectionID
    /// How many files one patch request asks for.
    static let filePageSize = 50

    static func turnID(_ turn: Int) -> String { "turn:\(turn)" }

    var turnNumber: Int? {
        kind == .turn && id.hasPrefix("turn:") ? Int(id.dropFirst("turn:".count)) : nil
    }

    /// Turn diffs count whitespace changes (RN useReviewSections.ts), and so does a commit, which is shown as it was made.
    /// The other scopes keep the host's default.
    var ignoresWhitespace: Bool? { kind == .turn || isCommit ? false : nil }

    static func turnPlaceholder(_ ref: ThreadReviewTurnRef, fileCount: Int? = nil) -> ThreadReviewSectionPayload {
        ThreadReviewSectionPayload(
            id: turnID(ref.turn), kind: .turn, title: ThreadReviewSectionL10n.turn(ref.turn),
            subtitle: fileCount.map { ThreadReviewSectionL10n.filesChanged($0) }, runID: ref.runID
        )
    }

    /// Adds a page of patches. Loaded files keep their place in the patch, which hunk actions and row ids count on.
    mutating func append(_ page: ThreadReviewPatchPage, asked: [ThreadReviewFileStat]) {
        let known = loadedPaths ?? []
        let all = known.union(page.completePaths)
        diff = (diff ?? "") + page.text
        if page.isCut {
            isPatchCut = true
            if asked.count == 1, page.completePaths.isEmpty { oversizedPaths.insert(asked[0].path) }
        }
        let isComplete = (files ?? []).allSatisfy { all.contains($0.path) }
        loadedPaths = isComplete ? nil : all
        if isComplete { truncated = false }
        if isComplete { isPatchCut = false }
    }
}

extension LiveGoatCoreClient {
    /// The section of one list with the patch of its first files.
    func reviewSection(
        id: String, kind: ThreadReviewSectionKind, title: String, subtitle: String?, runID: String? = nil,
        list: ThreadDiffList, context: GitThreadContext, refresh: Bool = false
    ) async throws -> ThreadReviewSectionPayload {
        var section = ThreadReviewSectionPayload(
            id: id, kind: kind, title: title, subtitle: subtitle, diff: list.inlinePatch, diffHash: list.diffHash,
            files: list.files, truncated: list.isCut, baseRef: list.from, headRef: list.to, runID: runID,
            isPatchCut: list.isCut
        )
        guard list.inlinePatch == nil else { return section }
        guard !list.files.isEmpty else {
            section.diff = ""
            return section
        }
        guard let from = list.from, let to = list.to else { return section }
        let asked = Array(list.files.prefix(ThreadReviewSectionPayload.filePageSize))
        let page = try await reviewPatchPage(
            context: context, from: from, to: to, files: asked, ignoresWhitespace: section.ignoresWhitespace, refresh: refresh
        )
        section.truncated = true
        section.append(page, asked: asked)
        if list.isCut {
            section.truncated = true
            section.isPatchCut = true
        }
        return section
    }

    func reviewPatchPage(
        context: GitThreadContext, from: String, to: String, files: [ThreadReviewFileStat], ignoresWhitespace: Bool?,
        refresh: Bool = false
    ) async throws -> ThreadReviewPatchPage {
        var seen = Set<String>()
        let paths = files.flatMap { [$0.previousPath, $0.path].compactMap { $0 } }.filter { seen.insert($0).inserted }
        var payload: [String: Any] = ["from": from, "to": to, "paths": paths]
        if let ignoresWhitespace { payload["ignoreWhitespace"] = ignoresWhitespace }
        if refresh { payload["refresh"] = true }
        let root = try await performThreadDiffRPC("vcs_patch", context: context, payload: payload)
        // VcsPatch nests DiffPatch: {patch: {patch, truncated}}.
        let nested = root["patch"] as? [String: Any]
        guard let text = (nested?["patch"] as? String) ?? (root["patch"] as? String) ?? (root["diff"] as? String) else {
            throw GoatCoreError.rpcFailure(message: ThreadReviewSectionL10n.patchMissing())
        }
        return ThreadReviewPatchPage(
            patch: text, truncated: ((nested ?? root)["truncated"] as? Bool) == true, asked: files
        )
    }

    public func loadBranchReviewSection(thread: GoatThreadRef) async throws -> ThreadReviewSectionPayload? {
        let context = try resolveGitThreadContext(thread)
        let list = ThreadDiffList(root: try await performThreadDiffRPC(
            "vcs_diff", context: context, payload: ["scope": "branch", "refresh": true]
        ))
        // The host names the scope it answered for. Anything else is not the branch's diff.
        guard list.scope == "branch", list.state != "not_repository" else { return nil }
        try list.requireReady(orElse: ThreadReviewSectionL10n.branchUnavailable())
        guard !list.files.isEmpty else { return nil }
        return try await reviewSection(
            id: ThreadReviewSectionPayload.changesID, kind: .branchRange, title: ThreadReviewSectionL10n.changes(),
            subtitle: list.baseRef.map { "\($0) ... \(list.headRef ?? "HEAD")" }, list: list, context: context, refresh: true
        )
    }

    public func loadTurnReviewSection(thread: GoatThreadRef, runID: String, turn: Int) async throws -> ThreadReviewSectionPayload {
        let context = try resolveGitThreadContext(thread)
        let list = ThreadDiffList(root: try await performThreadDiffRPC(
            "vcs_diff", context: context, payload: ["scope": "turn", "runId": runID, "ignoreWhitespace": false]
        ))
        try list.requireReady(orElse: ThreadReviewSectionL10n.noCheckpoint())
        // For a run it does not know the host answers with the newest turn.
        guard list.turn == turn, list.runID == runID else {
            throw GoatCoreError.rpcFailure(message: ThreadReviewSectionL10n.noCheckpoint())
        }
        return try await reviewSection(
            id: ThreadReviewSectionPayload.turnID(turn), kind: .turn, title: ThreadReviewSectionL10n.turn(turn),
            subtitle: ThreadReviewSectionL10n.filesChanged(list.files.count), runID: runID, list: list, context: context
        )
    }

    public func loadReviewFilePatch(
        thread: GoatThreadRef, section: ThreadReviewSectionPayload, files: [ThreadReviewFileStat]
    ) async throws -> ThreadReviewPatchPage {
        guard let from = section.baseRef, let to = section.headRef else { throw ThreadDiffStaleError() }
        return try await reviewPatchPage(
            context: try resolveGitThreadContext(thread), from: from, to: to, files: files,
            ignoresWhitespace: section.ignoresWhitespace
        )
    }
}
