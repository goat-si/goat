import Foundation
import Observation

// MARK: - Query Parsing & List Filtering (RN pullRequestQuery.ts & pullRequestList.ts)

public struct ParsedPullRequestQuery: Sendable, Equatable {
    public var freeText: String
    public var labels: [String]
    public var excludedLabels: [String]
    public var author: String?
    public var draft: PullRequestDraftFilter?
    public var review: PullRequestReviewFilter?
    public var checks: PullRequestChecksFilter?

    public init(
        freeText: String = "",
        labels: [String] = [],
        excludedLabels: [String] = [],
        author: String? = nil,
        draft: PullRequestDraftFilter? = nil,
        review: PullRequestReviewFilter? = nil,
        checks: PullRequestChecksFilter? = nil
    ) {
        self.freeText = freeText
        self.labels = labels
        self.excludedLabels = excludedLabels
        self.author = author
        self.draft = draft
        self.review = review
        self.checks = checks
    }
}

public enum PullRequestFilterRules {
    /// RN `parsePullRequestQuery` (`pullRequestQuery.ts:53-206`).
    public static func parseQuery(_ raw: String) -> ParsedPullRequestQuery {
        let limited = String(raw.trimmingCharacters(in: .whitespacesAndNewlines).prefix(200))
        guard !limited.isEmpty else { return ParsedPullRequestQuery() }
        var result = ParsedPullRequestQuery()
        var words: [String] = []
        let ignoredPrefixes: Set<String> = ["is", "archived", "state", "repo", "org", "user", "sort", "type"]

        for token in tokenize(limited) {
            let lower = token.lowercased()
            if lower.hasPrefix("-label:") {
                let val = stripQuotes(String(token.dropFirst(7)))
                if !val.isEmpty && result.excludedLabels.count < 10 { result.excludedLabels.append(val) }
            } else if lower.hasPrefix("label:") {
                let val = stripQuotes(String(token.dropFirst(6)))
                if !val.isEmpty && result.labels.count < 10 { result.labels.append(val) }
            } else if lower.hasPrefix("author:") {
                let val = stripQuotes(String(token.dropFirst(7)))
                if !val.isEmpty { result.author = val == "@me" ? "me" : val }
            } else if lower == "draft:true" || lower == "is:draft" {
                result.draft = .only
            } else if lower == "draft:false" || lower == "-is:draft" || lower == "-draft:true" {
                result.draft = .hide
            } else if lower.hasPrefix("review:") {
                switch String(lower.dropFirst(7)) {
                case "approved": result.review = .approved
                case "changes_requested", "changes-requested": result.review = .changesRequested
                case "required", "review-required": result.review = .reviewRequired
                case "none": result.review = PullRequestReviewFilter.none
                default: words.append(token)
                }
            } else if lower.hasPrefix("status:") || lower.hasPrefix("checks:") {
                let val = lower.hasPrefix("status:") ? String(lower.dropFirst(7)) : String(lower.dropFirst(7))
                switch val {
                case "success", "passing": result.checks = .passing
                case "failure", "failing": result.checks = .failing
                default: words.append(token)
                }
            } else if let colon = lower.firstIndex(of: ":") {
                let prefix = String(lower[..<colon])
                if ignoredPrefixes.contains(prefix) { continue }
                words.append(token)
            } else {
                words.append(token)
            }
        }
        result.freeText = words.joined(separator: " ")
        return result
    }

    /// RN `filterPullRequestList` (`pullRequestList.ts:502-566`).
    public static func filterList(
        _ entries: [PullRequestListEntry],
        controls: PullRequestListControls,
        query: String,
        environmentId: String?
    ) -> [PullRequestListEntry] {
        let parsed = parseQuery(query)
        let effectiveDraft = parsed.draft ?? controls.filters.draft
        let effectiveReview = parsed.review ?? controls.filters.review
        let effectiveChecks = parsed.checks ?? controls.filters.checks
        let effectiveAuthor = parsed.author ?? controls.filters.author
        let requiredLabels = controls.filters.selectedLabels + parsed.labels
        let excludedLabels = Set((controls.filters.excludedLabels + parsed.excludedLabels).map { $0.lowercased() })
        let words = parsed.freeText.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)

        var seen: [String: PullRequestListEntry] = [:]
        var orderedKeys: [String] = []
        for entry in entries {
            if let env = environmentId, !env.isEmpty, entry.environmentId != env { continue }
            if let projectId = controls.projectId, !projectId.isEmpty, entry.projectId != projectId { continue }

            switch controls.state {
            case .open:
                guard entry.state == .open || entry.state == .draft else { continue }
            case .closed:
                guard entry.state == .closed else { continue }
            case .merged:
                guard entry.state == .merged else { continue }
            case .all:
                break
            }

            switch controls.involvement {
            case .all: break
            case .reviewing: guard entry.viewerReviewRequested else { continue }
            case .authored: guard entry.viewerIsAuthor else { continue }
            }

            if let draft = effectiveDraft {
                let isDraft = entry.isDraft || entry.state == .draft
                if draft == .only && !isDraft { continue }
                if draft == .hide && isDraft { continue }
            }

            if let review = effectiveReview {
                switch review {
                case .approved: guard entry.reviewDecision == .approved else { continue }
                case .changesRequested: guard entry.reviewDecision == .changesRequested else { continue }
                case .reviewRequired: guard entry.reviewDecision == .reviewRequired || entry.viewerReviewRequested else { continue }
                case .none: guard entry.reviewDecision == .none && !entry.viewerReviewRequested else { continue }
                }
            }

            if let checks = effectiveChecks {
                switch checks {
                case .passing: guard entry.checksState == .passing else { continue }
                case .failing: guard entry.checksState == .failing else { continue }
                }
            }

            if let author = effectiveAuthor, !author.isEmpty {
                if author.caseInsensitiveCompare("me") == .orderedSame {
                    guard entry.viewerIsAuthor else { continue }
                } else {
                    guard entry.author?.login.caseInsensitiveCompare(author) == .orderedSame else { continue }
                }
            }

            let entryLabels = Set(entry.labels.map { $0.name.lowercased() })
            if !requiredLabels.allSatisfy({ entryLabels.contains($0.lowercased()) }) { continue }
            if !excludedLabels.isEmpty && !excludedLabels.isDisjoint(with: entryLabels) { continue }

            if !words.isEmpty {
                let haystack = [
                    entry.repository,
                    "#\(entry.number)",
                    entry.title,
                    entry.author?.login ?? "",
                    entry.headBranch,
                    entry.baseBranch,
                    entry.labels.map(\.name).joined(separator: " "),
                ].joined(separator: " ").lowercased()
                guard words.allSatisfy({ haystack.contains($0) }) else { continue }
            }

            let key = entry.dedupeKey
            if seen[key] == nil {
                orderedKeys.append(key)
                seen[key] = entry
            }
        }

        let deduped = orderedKeys.compactMap { seen[$0] }
        return deduped.sorted { lhs, rhs in
            switch controls.sort {
            case .updated: return lhs.updatedAtMs > rhs.updatedAtMs
            case .created: return lhs.createdAtMs > rhs.createdAtMs
            case .oldest: return lhs.updatedAtMs < rhs.updatedAtMs
            }
        }
    }

    /// RN `pullRequestFilterChoices` (`pullRequestList.ts:437-454`): max 100 case-insensitive unique items.
    public static func filterChoices(
        selected: [String],
        loaded: [String],
        hosted: [String],
        query: String
    ) -> [String] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matchingLoaded = loaded.filter { needle.isEmpty || $0.lowercased().contains(needle) }
        let ordered = selected + Array(matchingLoaded.prefix(50)) + hosted + Array(matchingLoaded.dropFirst(50))
        var seen = Set<String>()
        var result: [String] = []
        for item in ordered {
            let key = item.lowercased()
            if seen.insert(key).inserted {
                result.append(item)
                if result.count >= 100 { break }
            }
        }
        return result
    }

    /// RN `classifyChangedFile` (`pullRequestFileFilters.ts:5-27`): hides test and mock files when enabled.
    public static func isTestOrMockFile(_ path: String) -> Bool {
        let lower = path.lowercased()
        let components = lower.split(separator: "/").map(String.init)
        if components.contains(where: { $0 == "__tests__" || $0 == "__mocks__" || $0 == "tests" || $0 == "test" || $0 == "mocks" }) {
            return true
        }
        let filename = components.last ?? lower
        let patterns = [".test.", ".spec.", "_test.", "tests.swift", "test.swift", "mock.swift", "mocks.swift"]
        return patterns.contains { filename.contains($0) }
    }

    /// RN `groupByDirectory` (`pullRequestFileSections.ts:17-37`): preserves order, starts a new group when adjacent directories differ.
    public static func groupFilesByDirectory(_ files: [DiffFileDetail]) -> [(directory: String, files: [DiffFileDetail])] {
        var groups: [(directory: String, files: [DiffFileDetail])] = []
        for file in files {
            let dir = directoryName(for: file.summary.path)
            if let last = groups.last, last.directory == dir {
                groups[groups.count - 1].files.append(file)
            } else {
                groups.append((directory: dir, files: [file]))
            }
        }
        return groups
    }

    public static func directoryName(for path: String) -> String {
        guard let slash = path.lastIndex(of: "/") else { return "" }
        return String(path[..<slash])
    }

    public static func fileBasename(for path: String) -> String {
        guard let slash = path.lastIndex(of: "/") else { return path }
        return String(path[path.index(after: slash)...])
    }

    private static func tokenize(_ text: String) -> [String] {
        var tokens: [String] = []
        var current = ""
        var inQuotes = false
        for char in text {
            if char == "\"" {
                inQuotes.toggle()
                current.append(char)
            } else if char.isWhitespace && !inQuotes {
                if !current.isEmpty { tokens.append(current); current = "" }
            } else {
                current.append(char)
            }
        }
        if !current.isEmpty { tokens.append(current) }
        return tokens
    }

    private static func stripQuotes(_ value: String) -> String {
        if value.count >= 2, value.hasPrefix("\""), value.hasSuffix("\"") {
            return String(value.dropFirst().dropLast())
        }
        return value
    }
}

// MARK: - Activity Filtering (RN pullRequestActivityFilter.ts)

public enum PullRequestActivityKindFilter: String, CaseIterable, Identifiable, Sendable, Equatable {
    case all
    case comments
    case commits

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .all: return ForgeText.kindAll.string()
        case .comments: return ForgeText.kindComments.string()
        case .commits: return ForgeText.kindCommits.string()
        }
    }
}

public enum PullRequestTimelineRow: Identifiable, Sendable, Equatable {
    case comment(PullRequestActivityComment)
    case discussion(PullRequestActivityThread)
    case commit(PullRequestActivityCommit)

    public var id: String {
        switch self {
        case .comment(let c): return "comment:\(c.id)"
        case .discussion(let d): return "discussion:\(d.id)"
        case .commit(let c): return "commit:\(c.oid)"
        }
    }

    public var timestampMs: UInt64 {
        switch self {
        case .comment(let c): return c.createdAtMs
        case .discussion(let d): return d.createdAtMs
        case .commit(let c): return c.committedAtMs
        }
    }
}

public enum PullRequestActivityFilterRules {
    public static func rows(
        from activity: PullRequestActivityRecord,
        kind: PullRequestActivityKindFilter,
        visibility: PullRequestActivityVisibility,
        newestFirst: Bool
    ) -> (rows: [PullRequestTimelineRow], hiddenCount: Int) {
        var rows: [PullRequestTimelineRow] = []
        var hiddenCount = 0

        if kind != .commits {
            for comment in activity.comments {
                let isVerdict = comment.reviewState == "APPROVED" || comment.reviewState == "CHANGES_REQUESTED"
                if !visibility.bots && (comment.author?.isBot == true) && !isVerdict {
                    hiddenCount += 1
                    continue
                }
                if !visibility.resolved && comment.reviewState?.uppercased() == "DISMISSED" {
                    hiddenCount += 1
                    continue
                }
                rows.append(.comment(comment))
            }
            for disc in activity.discussions {
                if !visibility.resolved && disc.thread.isResolved {
                    hiddenCount += 1
                    continue
                }
                let allBots = !disc.thread.comments.isEmpty
                    && disc.nextCommentsCursor == nil
                    && disc.thread.comments.allSatisfy { disc.commentMetadataByID[$0.id]?.isBot == true }
                if !visibility.bots && allBots {
                    hiddenCount += 1
                    continue
                }
                rows.append(.discussion(disc))
            }
        }

        if kind != .comments {
            for commit in activity.commits {
                rows.append(.commit(commit))
            }
        }

        rows.sort { lhs, rhs in
            if lhs.timestampMs == rhs.timestampMs { return lhs.id < rhs.id }
            return newestFirst ? lhs.timestampMs > rhs.timestampMs : lhs.timestampMs < rhs.timestampMs
        }
        return (rows, hiddenCount)
    }
}

/// Resolves a `GoatPullRequestDiffFocus` (from guide excerpts or deep links) to the first matching
/// flattened line index in `PRInlineReviewViewModel.lines(for:)`.
public enum PullRequestFileFocusResolver {
    public static func lineIndex(in lines: [DiffLineItem], focus: GoatPullRequestDiffFocus) -> Int? {
        let lower = min(focus.start, focus.end)
        let upper = max(focus.start, focus.end)
        let side = focus.side.lowercased()
        let endSide = focus.endSide?.lowercased() ?? side
        for (index, line) in lines.enumerated() {
            let matchesLeft = (side == "left" || endSide == "left")
                && line.oldLine.map { $0 >= lower && $0 <= upper } == true
            let matchesRight = (side == "right" || endSide == "right")
                && line.newLine.map { $0 >= lower && $0 <= upper } == true
            if matchesLeft || matchesRight { return index }
        }
        return lines.firstIndex { line in
            line.newLine.map { $0 >= lower && $0 <= upper } == true
                || line.oldLine.map { $0 >= lower && $0 <= upper } == true
        }
    }
}

/// Stateful pagination & file/line target seeker for `PullRequestFileScreenView`
/// (RN `PullRequestRouteScreen.tsx:925-995`): seeks across any number of pages until the target
/// path is loaded or pagination is exhausted, preserves pending jumps across concurrent in-flight
/// loads and transient errors, and only emits a scroll anchor once the target file is present.
@Observable
@MainActor
public final class PullRequestDiffTargetSeeker {
    public struct ResolvedTarget: Sendable, Equatable {
        public let path: String
        public let lineIndex: Int?
        public let anchorID: String
    }

    public private(set) var files: [DiffFileDetail] = []
    public private(set) var withheldFiles: [PullRequestWithheldFileInfo] = []
    public private(set) var nextCursor: String?
    public private(set) var truncationNotice: String?
    public private(set) var isLoadingMore = false
    public private(set) var moreError: String?
    public private(set) var pendingTargetPath: String?
    public private(set) var pendingFocus: GoatPullRequestDiffFocus?
    public private(set) var targetNotFoundPath: String?
    public private(set) var lastResolvedTarget: ResolvedTarget?

    private var seenCursors: Set<String> = []

    public init() {}

    public func reset(with page: PullRequestDiffPage) {
        files = page.files
        withheldFiles = page.withheldFiles
        nextCursor = page.nextCursor
        truncationNotice = page.truncationNotice
        moreError = nil
        targetNotFoundPath = nil
        lastResolvedTarget = nil
        seenCursors = []
    }

    public func replaceWithheldFile(_ loaded: DiffFileDetail) {
        if let idx = files.firstIndex(where: { $0.summary.path == loaded.summary.path }) {
            files[idx] = loaded
        } else {
            files.append(loaded)
        }
        withheldFiles.removeAll { $0.path == loaded.summary.path }
        _ = resolvePendingIfPresent()
    }

    /// Sets a target path (and optional focus range) and seeks through remaining pages until found,
    /// exhausted, or interrupted by a page error. Safe to call while pagination is already in flight.
    @discardableResult
    public func seekTarget(
        path: String,
        focus: GoatPullRequestDiffFocus? = nil,
        fetchPage: @MainActor (String) async throws -> PullRequestDiffPage
    ) async -> ResolvedTarget? {
        guard !path.isEmpty else { return nil }
        pendingTargetPath = path
        pendingFocus = focus
        targetNotFoundPath = nil
        if let resolved = resolvePendingIfPresent() { return resolved }
        return await continueSeekingPendingTarget(fetchPage: fetchPage)
    }

    /// Loads the next diff page (e.g. manual "Load more" / "Retry loading remaining files") and
    /// automatically resumes seeking any preserved `pendingTargetPath`.
    @discardableResult
    public func loadMoreAndResumePending(
        fetchPage: @MainActor (String) async throws -> PullRequestDiffPage
    ) async -> ResolvedTarget? {
        guard !isLoadingMore else { return nil }
        if pendingTargetPath != nil {
            return await continueSeekingPendingTarget(fetchPage: fetchPage)
        }
        let succeeded = await fetchNextSinglePage(fetchPage: fetchPage)
        if pendingTargetPath != nil {
            if let resolved = resolvePendingIfPresent() { return resolved }
            return succeeded ? await continueSeekingPendingTarget(fetchPage: fetchPage) : nil
        }
        return nil
    }

    public func resolvePendingIfPresent() -> ResolvedTarget? {
        guard let target = pendingTargetPath else { return nil }
        guard let file = files.first(where: { $0.summary.path == target }) else {
            if nextCursor == nil && moreError == nil && !withheldFiles.contains(where: { $0.path == target }) {
                targetNotFoundPath = target
                pendingTargetPath = nil
                pendingFocus = nil
            }
            return nil
        }
        let flattened = file.hunks.flatMap(\.lines)
        let lineIndex = pendingFocus.flatMap { PullRequestFileFocusResolver.lineIndex(in: flattened, focus: $0) }
        let anchorID = lineIndex.map { PRInlineReviewDiffContent.lineAnchorID(path: target, lineIndex: $0) }
            ?? PRInlineReviewDiffContent.fileAnchorID(for: target)
        let resolved = ResolvedTarget(path: target, lineIndex: lineIndex, anchorID: anchorID)
        lastResolvedTarget = resolved
        pendingTargetPath = nil
        pendingFocus = nil
        targetNotFoundPath = nil
        return resolved
    }

    private func continueSeekingPendingTarget(
        fetchPage: @MainActor (String) async throws -> PullRequestDiffPage
    ) async -> ResolvedTarget? {
        if isLoadingMore { return nil }
        while pendingTargetPath != nil {
            if let resolved = resolvePendingIfPresent() { return resolved }
            guard let cursor = nextCursor else {
                _ = resolvePendingIfPresent()
                return nil
            }
            guard seenCursors.insert(cursor).inserted else {
                moreError = GoatL10n.sourceText("Pagination cursor repeated before finding \(pendingTargetPath ?? "target file").")
                return nil
            }
            let succeeded = await fetchNextSinglePage(cursor: cursor, fetchPage: fetchPage)
            if !succeeded {
                seenCursors.remove(cursor)
                return nil
            }
        }
        return lastResolvedTarget
    }

    private func fetchNextSinglePage(
        cursor overrideCursor: String? = nil,
        fetchPage: @MainActor (String) async throws -> PullRequestDiffPage
    ) async -> Bool {
        guard let cursor = overrideCursor ?? nextCursor, !isLoadingMore else { return false }
        isLoadingMore = true
        moreError = nil
        defer { isLoadingMore = false }
        do {
            let page = try await fetchPage(cursor)
            let existing = Set(files.map(\.summary.path))
            files.append(contentsOf: page.files.filter { !existing.contains($0.summary.path) })
            let existingWithheld = Set(withheldFiles.map(\.path))
            withheldFiles.append(contentsOf: page.withheldFiles.filter { !existingWithheld.contains($0.path) })
            nextCursor = page.nextCursor
            if let notice = page.truncationNotice, !notice.isEmpty { truncationNotice = notice }
            return true
        } catch {
            moreError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: GoatL10n.sourceText("Could not load more files."))
            return false
        }
    }
}

/// Evaluates RN stack-merge scope, eligibility, and guards (`pullRequestStack.ts:4-25,80-85`, `PullRequestMergeControls.tsx:66-98`).
public struct PullRequestStackMergeEvaluation: Sendable, Equatable {
    public let layers: [PullRequestStackLayer]
    public let heads: [PullRequestStackExpectedHead]
    public let blockedReason: String?
    public let canMergeSingle: Bool
}

public enum PullRequestStackMergeEvaluator {
    public static func evaluate(
        stack: PullRequestStackRecord?,
        number: Int,
        singular: String,
        supportsStackActions: Bool,
        isStackLoaded: Bool,
        stackLoadError: String?
    ) -> PullRequestStackMergeEvaluation {
        let isFresh = stack?.isFresh ?? isStackLoaded
        let canMergeSingle = !supportsStackActions || (stack == nil && isFresh && stackLoadError == nil)
        guard let stack else {
            let reason: String? = canMergeSingle ? nil : (
                stackLoadError != nil
                    ? GoatL10n.sourceText("Couldn't check stack membership. Refresh before merging.")
                    : GoatL10n.sourceText("Checking stack membership…")
            )
            return PullRequestStackMergeEvaluation(layers: [], heads: [], blockedReason: reason, canMergeSingle: canMergeSingle)
        }
        guard supportsStackActions else {
            return PullRequestStackMergeEvaluation(layers: [], heads: [], blockedReason: GoatL10n.sourceText("This environment can display stacks but cannot merge them."), canMergeSingle: false)
        }
        guard stack.isFresh && isStackLoaded && stackLoadError == nil else {
            return PullRequestStackMergeEvaluation(layers: [], heads: [], blockedReason: GoatL10n.sourceText("Refresh the stack before merging."), canMergeSingle: false)
        }
        guard let pos = stack.layers.firstIndex(where: { $0.number == number }) else {
            return PullRequestStackMergeEvaluation(layers: [], heads: [], blockedReason: leftStackReason(singular), canMergeSingle: false)
        }
        let layers = stack.layers[...pos].filter { $0.state != .merged }
        let heads: [PullRequestStackExpectedHead] = layers.compactMap { layer in
            guard let sha = layer.headSha, !sha.isEmpty else { return nil }
            return PullRequestStackExpectedHead(number: layer.number, headSha: sha)
        }
        let isOpenLayer: (PullRequestStackLayer) -> Bool = { $0.state == .open || $0.state == .draft }
        let isDraftLayer: (PullRequestStackLayer) -> Bool = { $0.isDraft || $0.state == .draft }
        let reason: String?
        if !isOpenLayer(stack.layers[pos]) || layers.isEmpty {
            reason = noOpenLayersReason(singular)
        } else if layers.contains(where: { !isOpenLayer($0) }) {
            reason = GoatL10n.sourceText("Reopen the closed layers before merging this stack.")
        } else if layers.contains(where: isDraftLayer) {
            reason = GoatL10n.sourceText("Mark every layer being merged ready for review.")
        } else if heads.count != layers.count {
            reason = GoatL10n.sourceText("Refresh the stack to load its latest revisions before merging.")
        } else {
            reason = nil
        }
        return PullRequestStackMergeEvaluation(layers: layers, heads: heads, blockedReason: reason, canMergeSingle: false)
    }

    private static func leftStackReason(_ singular: String) -> String {
        switch singular {
        case "pull request": GoatL10n.sourceText("This pull request is no longer in the stack. Refresh it.")
        case "merge request": GoatL10n.sourceText("This merge request is no longer in the stack. Refresh it.")
        default: "This \(singular) is no longer in the stack. Refresh it."
        }
    }

    private static func noOpenLayersReason(_ singular: String) -> String {
        switch singular {
        case "pull request": GoatL10n.sourceText("There are no open layers to merge through this pull request.")
        case "merge request": GoatL10n.sourceText("There are no open layers to merge through this merge request.")
        default: "There are no open layers to merge through this \(singular)."
        }
    }
}
