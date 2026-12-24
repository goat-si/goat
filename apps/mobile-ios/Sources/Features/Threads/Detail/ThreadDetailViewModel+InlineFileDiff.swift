import Foundation

/// Pure RN-parity helper for extracting, matching, and bounding inline `file_change` diffs
/// (`packages/goat2-client/src/work-log/fileChangeDiff.ts`, `packages/client-runtime/src/work-log/fileChangeDiff.ts`,
/// and `apps/mobile/src/features/threads/FileChangeInlineDiff.tsx`).
public enum ThreadInlineFileDiffExtractor {
    /// RN `INLINE_DIFF_MAX_LINES` (`packages/goat2-client/src/work-log/fileChangeDiff.ts:13`).
    public static let inlineDiffMaxLines = 400

    public static func nonEmptyPatch(_ value: Any?) -> String? {
        guard let str = value as? String else { return nil }
        return str.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : str
    }

    /// Extracts an inline unified diff from a `file_change` wire object (`item.completed` or `get_turn_item`).
    /// Mirrors RN `FileChangeInlineDiff.tsx:66-76`: prefers `patch`, skips `diffStr`/`diff` when `patchOmitted`
    /// is true on the log line (so the full patch is fetched lazily via `get_turn_item`), and checks `changes[]`.
    public static func extractInlinePatch(from item: [String: Any], patchOmitted: Bool) -> String? {
        if let patch = nonEmptyPatch(item["patch"]) {
            return patch
        }
        if !patchOmitted {
            if let diffStr = nonEmptyPatch(item["diffStr"]) {
                return diffStr
            }
            if let diff = nonEmptyPatch(item["diff"]) {
                return diff
            }
        }
        if let changes = item["changes"] as? [[String: Any]] {
            let changePatches: [String] = changes.compactMap { change in
                if let patch = nonEmptyPatch(change["patch"]) {
                    return patch
                }
                if !patchOmitted {
                    return nonEmptyPatch(change["diff"]) ?? nonEmptyPatch(change["diffStr"])
                }
                return nil
            }
            if !changePatches.isEmpty {
                return changePatches.joined(separator: "\n")
            }
        }
        return nil
    }

    /// Failed `file_change` items carry provider errors in `diffStr` / `diff` / `error` (`thread-work-log.tsx:1171`).
    public static func extractFailureDetail(from item: [String: Any]) -> String? {
        nonEmptyPatch(item["diffStr"])
            ?? nonEmptyPatch(item["diff"])
            ?? nonEmptyPatch(item["error"])
            ?? nonEmptyPatch(item["message"])
    }

    /// Extracts a unified diff from the payload returned by `loadKeptItemOutput` (`get_turn_item`),
    /// handling both canonical JSON responses (`turnItem` / `item` / `body`) and raw unified diff text.
    public static func extractFetchedPatch(
        from rawPayload: String,
        targetPaths: [String] = [],
        workspaceRoot: String? = nil
    ) -> String? {
        let trimmed = rawPayload.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        let extracted: String?
        if let root = LiveGoatCoreClientProjections.parseJSONObject(trimmed) {
            let unwrappedRoot = (root["value"] as? [String: Any]) ?? root
            let itemObj = (unwrappedRoot["turnItem"] as? [String: Any])
                ?? (unwrappedRoot["item"] as? [String: Any])
                ?? unwrappedRoot
            let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
            extracted = extractInlinePatch(from: bodyObj, patchOmitted: false)
                ?? extractInlinePatch(from: itemObj, patchOmitted: false)
        } else if isNonObjectJSONLiteral(trimmed) {
            extracted = nil
        } else {
            extracted = rawPayload
        }

        guard let patch = extracted, !patch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return nil
        }
        guard !targetPaths.isEmpty else { return stripTrailingNewlines(patch) }
        // RN `FileChangeInlineDiff.tsx:114`: an edit's own patch holds only its files, so if path
        // normalization didn't match any section, still return the full edit patch rather than empty.
        if let matched = extractMatchingFilePatch(from: patch, targetPaths: targetPaths, workspaceRoot: workspaceRoot) {
            return matched
        }
        return stripTrailingNewlines(patch)
    }

    /// Extracts the unified diff sections matching `targetPaths` from a multi-file git patch,
    /// mirroring RN `findPatchFile` (`fileChangeDiff.ts:56-95`) and `extractFilePatch`.
    public static func extractMatchingFilePatch(
        from multiFilePatch: String,
        targetPaths: [String],
        workspaceRoot: String?
    ) -> String? {
        let normalizedPatch = normalizeLineEndings(multiFilePatch)
        guard !normalizedPatch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        let sections = splitGitPatchSections(normalizedPatch)
        guard !sections.isEmpty else { return nil }
        guard !targetPaths.isEmpty else {
            return sections.map(\.rawSection).joined(separator: "\n")
        }

        var matchedIndices: [Int] = []
        var seenIndices: Set<Int> = []
        for target in targetPaths where !target.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            if let idx = findBestSectionIndex(in: sections, targetPath: target, workspaceRoot: workspaceRoot),
               seenIndices.insert(idx).inserted {
                matchedIndices.append(idx)
            }
        }
        guard !matchedIndices.isEmpty else { return nil }
        return matchedIndices.sorted().map { sections[$0].rawSection }.joined(separator: "\n")
    }

    /// Counts rendered diff lines inside hunks (excluding unchanged lines collapsed before hunks),
    /// mirroring RN `inlineDiffLineCount` (`packages/goat2-client/src/work-log/fileChangeDiff.ts:19-21`).
    public static func inlineDiffLineCount(for unifiedDiff: String) -> Int {
        let normalized = normalizeLineEndings(unifiedDiff)
        let lines = normalized.components(separatedBy: "\n")
        var sawHunk = false
        var insideHunk = false
        var hunkLines = 0
        for line in lines {
            if line.hasPrefix("@@ ") || line.hasPrefix("@@") {
                sawHunk = true
                insideHunk = true
                continue
            }
            if line.hasPrefix("diff --git ") {
                insideHunk = false
                continue
            }
            if insideHunk {
                hunkLines += 1
            }
        }
        return sawHunk ? hunkLines : lines.count
    }

    /// Formats a display path for the inline diff header, relativized against `workspaceRoot` when inside it.
    public static func displayPath(
        for targetPaths: [String],
        fallbackLabel: String,
        workspaceRoot: String?
    ) -> String? {
        let raw = targetPaths.first(where: { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
            ?? fallbackLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return nil }
        let normalized = normalizeDiffPath(raw)
        if let root = workspaceRoot.map(normalizeDiffPath), !root.isEmpty {
            let prefix = "\(workspacePrefixKey(root))/"
            if workspacePrefixKey(normalized).hasPrefix(prefix) {
                let rel = String(normalized.dropFirst(root.count + 1))
                if !rel.isEmpty { return rel }
            }
        }
        return normalized
    }

    // MARK: - Private Patch Parsing Helpers

    private struct ParsedPatchSection {
        let oldPath: String?
        let newPath: String?
        let rawSection: String
    }

    private static func splitGitPatchSections(_ normalizedPatch: String) -> [ParsedPatchSection] {
        let lines = normalizedPatch.components(separatedBy: "\n")
        var sectionStarts: [Int] = []
        for (idx, line) in lines.enumerated() where line.hasPrefix("diff --git ") {
            sectionStarts.append(idx)
        }
        if sectionStarts.isEmpty {
            let (oldPath, newPath) = parseHeaderPaths(from: lines)
            guard oldPath != nil || newPath != nil else { return [] }
            return [ParsedPatchSection(
                oldPath: oldPath,
                newPath: newPath,
                rawSection: stripTrailingNewlines(normalizedPatch)
            )]
        }

        var result: [ParsedPatchSection] = []
        result.reserveCapacity(sectionStarts.count)
        for i in sectionStarts.indices {
            let start = sectionStarts[i]
            let end = (i + 1 < sectionStarts.count) ? sectionStarts[i + 1] : lines.count
            let slice = Array(lines[start..<end])
            let raw = stripTrailingNewlines(slice.joined(separator: "\n"))
            guard !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            let (oldPath, newPath) = parseHeaderPaths(from: slice)
            result.append(ParsedPatchSection(oldPath: oldPath, newPath: newPath, rawSection: raw))
        }
        return result
    }

    private static func parseHeaderPaths(from lines: [String]) -> (oldPath: String?, newPath: String?) {
        var oldPath: String?
        var newPath: String?
        for line in lines {
            if line.hasPrefix("@@ ") { break }
            if line.hasPrefix("diff --git "), oldPath == nil, newPath == nil {
                let parsed = parseDiffGitLine(line)
                oldPath = parsed.oldPath
                newPath = parsed.newPath
            } else if line.hasPrefix("--- ") {
                let candidate = cleanGitHeaderPath(String(line.dropFirst(4)), stripPrefix: "a/")
                if let candidate { oldPath = candidate }
            } else if line.hasPrefix("+++ ") {
                let candidate = cleanGitHeaderPath(String(line.dropFirst(4)), stripPrefix: "b/")
                if let candidate { newPath = candidate }
            } else if line.hasPrefix("rename from ") {
                if let candidate = cleanGitHeaderPath(String(line.dropFirst("rename from ".count)), stripPrefix: nil) {
                    oldPath = candidate
                }
            } else if line.hasPrefix("rename to ") {
                if let candidate = cleanGitHeaderPath(String(line.dropFirst("rename to ".count)), stripPrefix: nil) {
                    newPath = candidate
                }
            }
        }
        return (oldPath, newPath)
    }

    private static func parseDiffGitLine(_ line: String) -> (oldPath: String?, newPath: String?) {
        let rest = String(line.dropFirst("diff --git ".count))
        if let range = rest.range(of: " b/") {
            let lhs = cleanGitHeaderPath(String(rest[..<range.lowerBound]), stripPrefix: "a/")
            let rhs = cleanGitHeaderPath(String(rest[rest.index(after: range.lowerBound)...]), stripPrefix: "b/")
            return (lhs, rhs)
        }
        if let range = rest.range(of: "\" \"b/") {
            let lhs = cleanGitHeaderPath(String(rest[...range.lowerBound]), stripPrefix: "a/")
            let rhsStart = rest.index(range.lowerBound, offsetBy: 2)
            let rhs = cleanGitHeaderPath(String(rest[rhsStart...]), stripPrefix: "b/")
            return (lhs, rhs)
        }
        return (nil, nil)
    }

    private static func cleanGitHeaderPath(_ raw: String, stripPrefix: String?) -> String? {
        var path = raw
        if let tabIdx = path.firstIndex(of: "\t") {
            path = String(path[..<tabIdx])
        }
        path = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !path.isEmpty, path != "/dev/null" else { return nil }
        if path.hasPrefix("\""), path.hasSuffix("\""), path.count >= 2 {
            path = unescapeGitQuotedPath(String(path.dropFirst().dropLast()))
        }
        if let stripPrefix, path.hasPrefix(stripPrefix) {
            path = String(path.dropFirst(stripPrefix.count))
        }
        return path.isEmpty ? nil : path
    }

    private static func unescapeGitQuotedPath(_ value: String) -> String {
        var bytes: [UInt8] = []
        let chars = Array(value)
        var i = 0
        while i < chars.count {
            if chars[i] == "\\", i + 1 < chars.count {
                let next = chars[i + 1]
                switch next {
                case "n": bytes.append(0x0A); i += 2; continue
                case "t": bytes.append(0x09); i += 2; continue
                case "r": bytes.append(0x0D); i += 2; continue
                case "\\": bytes.append(0x5C); i += 2; continue
                case "\"": bytes.append(0x22); i += 2; continue
                default:
                    if i + 3 < chars.count,
                       let octal = UInt8(String(chars[(i + 1)...(i + 3)]), radix: 8) {
                        bytes.append(octal)
                        i += 4
                        continue
                    }
                }
            }
            bytes.append(contentsOf: String(chars[i]).utf8)
            i += 1
        }
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func findBestSectionIndex(
        in sections: [ParsedPatchSection],
        targetPath: String,
        workspaceRoot: String?
    ) -> Int? {
        let target = normalizeDiffPath(targetPath)
        let root = workspaceRoot.map(normalizeDiffPath)
        let relative: String?
        if let root, !root.isEmpty, workspacePrefixKey(target).hasPrefix("\(workspacePrefixKey(root))/") {
            relative = String(target.dropFirst(root.count + 1))
        } else if isAbsoluteDiffPath(target) {
            relative = nil
        } else {
            relative = target
        }

        func matches(_ candidate: String) -> Bool {
            guard !candidate.isEmpty else { return false }
            if let relative {
                return candidate == relative || candidate.hasSuffix("/\(relative)")
            }
            return target == candidate || target.hasSuffix("/\(candidate)")
        }

        var bestIndex: Int?
        var bestScore = Int.min
        for (idx, section) in sections.enumerated() {
            for rawCandidate in [section.newPath, section.oldPath].compactMap({ $0 }) {
                let candidate = normalizeDiffPath(rawCandidate)
                guard matches(candidate) else { continue }
                // Relative match prefers shortest prefix; suffix match prefers longest patch path.
                let score = (relative != nil) ? -candidate.count : candidate.count
                if bestIndex == nil || score > bestScore {
                    bestIndex = idx
                    bestScore = score
                }
            }
        }
        return bestIndex
    }

    private static func normalizeDiffPath(_ path: String) -> String {
        var result = path.replacingOccurrences(of: "\\", with: "/")
        while result.hasPrefix("./") {
            result.removeFirst(2)
        }
        while result.hasSuffix("/") {
            result.removeLast()
        }
        return result
    }

    private static func workspacePrefixKey(_ path: String) -> String {
        guard path.count >= 2 else { return path }
        let idx1 = path.index(after: path.startIndex)
        if path[path.startIndex].isASCII, path[path.startIndex].isLetter, path[idx1] == ":" {
            return path[path.startIndex].uppercased() + String(path[idx1...])
        }
        return path
    }

    private static func isAbsoluteDiffPath(_ path: String) -> Bool {
        if path.hasPrefix("/") { return true }
        if path.count >= 3 {
            let idx1 = path.index(after: path.startIndex)
            let idx2 = path.index(after: idx1)
            if path[path.startIndex].isASCII, path[path.startIndex].isLetter, path[idx1] == ":", path[idx2] == "/" {
                return true
            }
        }
        return false
    }

    private static func normalizeLineEndings(_ value: String) -> String {
        value
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
    }

    /// Drops trailing `\r`/`\n` without trimming a trailing single-space blank context line.
    private static func stripTrailingNewlines(_ value: String) -> String {
        var result = value
        while let last = result.last, last == "\n" || last == "\r" {
            result.removeLast()
        }
        return result
    }

    /// Rejects non-object JSON literals (`null`, `true`, `false`, `[]`, numbers) so empty RPC envelopes
    /// never render as fake unified diffs.
    private static func isNonObjectJSONLiteral(_ trimmed: String) -> Bool {
        guard let data = trimmed.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return false
        }
        return !(parsed is String)
    }
}

// MARK: - ThreadDetailViewModel Lazy Inline File-Change Diff Fetch

extension ThreadDetailViewModel {
    /// Host-scoped thread identifier carrying remote peer machine routing when `threadID` is raw.
    var inlineDiffScopedThreadID: String {
        if HostScopedThreadID.environmentID(from: threadID) != nil {
            return threadID
        }
        let env = (machineID?.trimmingCharacters(in: .whitespacesAndNewlines))
            .flatMap { $0.isEmpty ? nil : $0 }
            ?? feedDetail?.summary.machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        if let env, !env.isEmpty {
            return HostScopedThreadID.format(environmentID: env, threadID: threadID)
        }
        return threadID
    }

    private var inlineDiffEnvironmentID: String {
        if let scopedEnv = HostScopedThreadID.environmentID(from: threadID), !scopedEnv.isEmpty {
            return scopedEnv
        }
        if let explicit = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            return explicit
        }
        return feedDetail?.summary.machineID ?? ""
    }

    /// Unwraps `goat2-remote:<nodeId>:<rawThreadId>` into `GoatThreadRef(environmentId: nodeID, threadId: innerID)`
    /// matching `ThreadDetailView.resolvedSentAttachmentThreadRef` so `loadThreadReview` (`resolveGitThreadContext`)
    /// routes relayed peer threads through the hub with `machine`.
    var inlineDiffReviewThreadRef: GoatThreadRef {
        let trimmedThreadID = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedScope = HostScopedThreadID.parse(trimmedThreadID)
        let rawID = parsedScope?.threadID ?? trimmedThreadID
        if rawID.hasPrefix("goat2-remote:") {
            let rest = rawID.dropFirst("goat2-remote:".count)
            if let colon = rest.firstIndex(of: ":") {
                let rawNode = String(rest[..<colon])
                let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
                let innerID = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !nodeID.isEmpty, !innerID.isEmpty {
                    return GoatThreadRef(environmentId: nodeID, threadId: innerID)
                }
            }
        }
        return GoatThreadRef(environmentId: inlineDiffEnvironmentID, threadId: inlineDiffScopedThreadID)
    }

    /// Lazily loads and caches the unified diff for an expanded `.fileChange` work-log row when
    /// `inlineDiff` was withheld (`patchOmitted == true`) or backed by a turn checkpoint.
    public func ensureInlineFileDiffLoaded(for row: ThreadWorkActivityRow, forceRetry: Bool = false) async {
        let activity = row.activity
        guard activity.kind == .fileChange, activity.lifecycle != .failed else { return }
        if let existing = activity.inlineDiff,
           !existing.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return
        }
        guard feedState.beginInlineFileDiffLoad(
            for: activity.id,
            hasSettledCheckpoint: row.turnCheckpoint != nil,
            forceRetry: forceRetry
        ) else {
            return
        }

        let workspaceRoot = feedDetail?.workspaceRoot
        let targetPaths = activity.changedFiles
        let displayPath = ThreadInlineFileDiffExtractor.displayPath(
            for: targetPaths,
            fallbackLabel: activity.displayLabel,
            workspaceRoot: workspaceRoot
        )
        let scopedThreadID = inlineDiffScopedThreadID
        var fetchError: (any Error)?

        if activity.patchOmitted {
            do {
                let raw = try await client.loadKeptItemOutput(threadID: scopedThreadID, itemID: activity.id)
                if Task.isCancelled {
                    feedState.cancelInlineFileDiffLoad(for: activity.id)
                    return
                }
                if let patch = ThreadInlineFileDiffExtractor.extractFetchedPatch(
                    from: raw,
                    targetPaths: targetPaths,
                    workspaceRoot: workspaceRoot
                ) {
                    let count = ThreadInlineFileDiffExtractor.inlineDiffLineCount(for: patch)
                    feedState.finishInlineFileDiffLoad(
                        for: activity.id,
                        state: .loaded(
                            patch: patch,
                            displayPath: displayPath,
                            lineCount: count,
                            exceedsInlineLimit: count > ThreadInlineFileDiffExtractor.inlineDiffMaxLines
                        )
                    )
                    return
                }
            } catch {
                if Task.isCancelled || Self.isCancellation(error) {
                    feedState.cancelInlineFileDiffLoad(for: activity.id)
                    return
                }
                fetchError = error
            }
        }

        // Fallback: check turn checkpoint / review diff when `get_turn_item` returned empty/errored
        // or when the item has a turn checkpoint without an inline patch (RN `FileChangeInlineDiff.tsx:78-115`).
        if row.turnCheckpoint != nil || !targetPaths.isEmpty {
            do {
                let reviewRef = inlineDiffReviewThreadRef
                let snapshot = try await client.loadThreadReview(thread: reviewRef)
                if Task.isCancelled {
                    feedState.cancelInlineFileDiffLoad(for: activity.id)
                    return
                }
                if let fallbackPatch = Self.extractCheckpointFallbackPatch(
                    from: snapshot,
                    checkpoint: row.turnCheckpoint,
                    targetPaths: targetPaths,
                    workspaceRoot: workspaceRoot
                ) {
                    let count = ThreadInlineFileDiffExtractor.inlineDiffLineCount(for: fallbackPatch)
                    feedState.finishInlineFileDiffLoad(
                        for: activity.id,
                        state: .loaded(
                            patch: fallbackPatch,
                            displayPath: displayPath,
                            lineCount: count,
                            exceedsInlineLimit: count > ThreadInlineFileDiffExtractor.inlineDiffMaxLines
                        )
                    )
                    return
                }
            } catch {
                if Task.isCancelled || Self.isCancellation(error) {
                    feedState.cancelInlineFileDiffLoad(for: activity.id)
                    return
                }
                if fetchError == nil {
                    fetchError = error
                }
            }
        }

        if Task.isCancelled {
            feedState.cancelInlineFileDiffLoad(for: activity.id)
            return
        }
        if row.turnCheckpoint == nil && !activity.patchOmitted {
            feedState.finishInlineFileDiffLoad(
                for: activity.id,
                state: .empty(
                    message: GoatL10n.sourceText("The diff appears when this turn finishes."),
                    awaitingTurnSettlement: true
                )
            )
            return
        }
        if let fetchError {
            let reason = fetchError.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            let message = reason.isEmpty
                ? GoatL10n.sourceText("Couldn't load diff.") : GoatL10n.sourceText("Couldn't load diff: \(reason)")
            feedState.finishInlineFileDiffLoad(for: activity.id, state: .failed(message: message))
            return
        }
        feedState.finishInlineFileDiffLoad(
            for: activity.id,
            state: .empty(
                message: row.turnCheckpoint == nil
                    ? GoatL10n.sourceText("The diff appears when this turn finishes.")
                    : GoatL10n.sourceText("No net change to this file by the end of the turn."),
                awaitingTurnSettlement: row.turnCheckpoint == nil
            )
        )
    }

    private static func extractCheckpointFallbackPatch(
        from snapshot: ThreadReviewSnapshot,
        checkpoint: ThreadFeedCheckpoint?,
        targetPaths: [String],
        workspaceRoot: String?
    ) -> String? {
        let orderedSections: [ThreadReviewSectionPayload]
        if let turnCount = checkpoint?.turnCount {
            let turnSectionID = "turn:\(turnCount)"
            let preferred = snapshot.sections.filter { $0.id == turnSectionID }
            let others = snapshot.sections.filter { $0.id != turnSectionID }
            orderedSections = preferred + others
        } else {
            orderedSections = snapshot.sections
        }
        for section in orderedSections {
            guard let diff = section.diff,
                  !diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            if let matched = ThreadInlineFileDiffExtractor.extractMatchingFilePatch(
                from: diff,
                targetPaths: targetPaths,
                workspaceRoot: workspaceRoot
            ) {
                return matched
            }
        }
        return nil
    }
}
