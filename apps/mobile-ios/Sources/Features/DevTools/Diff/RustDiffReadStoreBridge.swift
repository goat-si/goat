import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Authoritative bridge over Rust `DiffReadStoreHandle`
/// (`crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs`).
/// Routes unified diff parsing, binary detection, truncation budgets, syntax hints, and
/// reviewed-file state through Rust when `GoatClientCore` is linked while preserving patch
/// file order and falling back gracefully if Rust rejects duplicate-path or >4 MiB diffs.
public final class RustDiffReadStoreBridge: @unchecked Sendable {
    private let lock = NSLock()
    #if canImport(GoatClientCore)
    private let handle = DiffReadStoreHandle(config: defaultDiffParseConfig())
    private var loadedPathsByScope: [DiffScope: Set<String>] = [:]
    #else
    private var filesByScope: [DiffScope: [DiffFileDetail]] = [:]
    private var reviewedByScope: [DiffScope: Set<String>] = [:]
    #endif

    public init() {}

    public static func parseUnifiedDiff(_ rawDiff: String, scope: DiffScope = .workingTree) -> [DiffFileDetail] {
        RustDiffReadStoreBridge().loadUnifiedDiff(scope: scope, rawDiff: rawDiff)
    }

    @discardableResult
    public func loadUnifiedDiff(scope: DiffScope, rawDiff: String) -> [DiffFileDetail] {
        lock.withLock {
            #if canImport(GoatClientCore)
            let ffiScope = Self.toFfiScope(scope)
            if let summaries = try? handle.loadUnifiedDiff(scope: ffiScope, rawDiff: rawDiff) {
                loadedPathsByScope[scope] = Set(summaries.map(\.path))
                let rawFiles = summaries.compactMap { (try? handle.fileDiff(scope: ffiScope, path: $0.path)).map(Self.fromFfiFile) }
                return Self.orderByPatchSequence(rawFiles, rawDiff: rawDiff)
            }
            // Fall back locally when Rust rejects duplicate-path (e.g. git typechange) or >4 MiB diffs
            // instead of silently blanking the diff view.
            loadedPathsByScope.removeValue(forKey: scope)
            return Self.fallbackParseUnifiedDiff(rawDiff)
            #else
            let parsed = Self.fallbackParseUnifiedDiff(rawDiff)
            let validPaths = Set(parsed.map(\.summary.path))
            let reviewed = (reviewedByScope[scope] ?? []).intersection(validPaths)
            reviewedByScope[scope] = reviewed
            let withReviewed = parsed.map { file in
                let s = file.summary
                return DiffFileDetail(
                    summary: DiffFileSummaryItem(
                        path: s.path, oldPath: s.oldPath, status: s.status, additions: s.additions,
                        deletions: s.deletions, isBinary: s.isBinary, isTruncated: s.isTruncated,
                        reviewed: reviewed.contains(s.path), syntaxHint: s.syntaxHint
                    ),
                    truncationReason: file.truncationReason, hunks: file.hunks
                )
            }
            filesByScope[scope] = withReviewed
            return withReviewed
            #endif
        }
    }

    public func isPathLoaded(scope: DiffScope, path: String) -> Bool {
        lock.withLock {
            #if canImport(GoatClientCore)
            return loadedPathsByScope[scope]?.contains(path) == true
            #else
            return filesByScope[scope]?.contains(where: { $0.summary.path == path }) == true
            #endif
        }
    }

    public func isReviewed(scope: DiffScope, path: String) -> Bool {
        lock.withLock {
            #if canImport(GoatClientCore)
            return (try? handle.fileDiff(scope: Self.toFfiScope(scope), path: path).summary.reviewed) ?? false
            #else
            return reviewedByScope[scope]?.contains(path) == true
            #endif
        }
    }

    /// Toggles reviewed state in Rust `DiffReadStoreHandle` when `path` is loaded in `scope`.
    @discardableResult
    public func toggleReviewedIfLoaded(scope: DiffScope, path: String) -> Bool? {
        lock.withLock {
            #if canImport(GoatClientCore)
            return try? handle.toggleReviewed(scope: Self.toFfiScope(scope), path: path)
            #else
            guard filesByScope[scope]?.contains(where: { $0.summary.path == path }) == true else { return nil }
            var set = reviewedByScope[scope] ?? []
            let next = !set.contains(path)
            if next { set.insert(path) } else { set.remove(path) }
            reviewedByScope[scope] = set
            return next
            #endif
        }
    }

    @discardableResult
    public func toggleReviewed(scope: DiffScope, path: String) -> Bool {
        toggleReviewedIfLoaded(scope: scope, path: path) ?? false
    }

    @discardableResult
    public func setReviewed(scope: DiffScope, path: String, reviewed: Bool) -> Bool {
        lock.withLock {
            #if canImport(GoatClientCore)
            return (try? handle.setReviewed(scope: Self.toFfiScope(scope), path: path, reviewed: reviewed)) ?? false
            #else
            guard filesByScope[scope]?.contains(where: { $0.summary.path == path }) == true else { return false }
            var set = reviewedByScope[scope] ?? []
            if reviewed { set.insert(path) } else { set.remove(path) }
            reviewedByScope[scope] = set
            return reviewed
            #endif
        }
    }

    public func clearScope(_ scope: DiffScope) {
        lock.withLock {
            #if canImport(GoatClientCore)
            _ = try? handle.clearScope(scope: Self.toFfiScope(scope))
            loadedPathsByScope.removeValue(forKey: scope)
            #else
            filesByScope.removeValue(forKey: scope)
            reviewedByScope.removeValue(forKey: scope)
            #endif
        }
    }

    #if canImport(GoatClientCore)
    private static func toFfiScope(_ scope: DiffScope) -> FfiDiffScope {
        switch scope { case .workingTree: .workingTree; case .staged: .staged; case .branchBase: .branchBase }
    }

    private static func fromFfiFile(_ file: FfiDiffFile) -> DiffFileDetail {
        let s = file.summary
        let status: DiffFileStatus = switch s.status {
        case .added: .added; case .modified: .modified; case .deleted: .deleted; case .renamed: .renamed; case .binary: .binary
        }
        let summary = DiffFileSummaryItem(
            path: s.path, oldPath: s.oldPath, status: status, additions: Int(s.additions), deletions: Int(s.deletions),
            isBinary: s.isBinary, isTruncated: s.isTruncated, reviewed: s.reviewed, syntaxHint: s.syntaxHint
        )
        let hunks = file.hunks.map { h in
            DiffHunkItem(
                header: h.header, heading: h.heading, oldStart: Int(h.oldStart), oldCount: Int(h.oldCount),
                newStart: Int(h.newStart), newCount: Int(h.newCount),
                lines: h.lines.map { l in
                    let kind: DiffLineKind = switch l.kind {
                    case .context: .context; case .addition: .addition; case .deletion: .deletion; case .noNewline: .noNewline
                    }
                    return DiffLineItem(kind: kind, oldLine: l.oldLine.map(Int.init), newLine: l.newLine.map(Int.init), content: l.content)
                }
            )
        }
        return DiffFileDetail(summary: summary, truncationReason: file.truncationReason, hunks: hunks)
    }

    /// Restores original patch file order (`DiffReadStore` stores files in a lexicographic `BTreeMap`).
    private static func orderByPatchSequence(_ files: [DiffFileDetail], rawDiff: String) -> [DiffFileDetail] {
        guard files.count > 1 else { return files }
        var orderByPath: [String: Int] = [:]
        var idx = 0
        var inHunk = false
        for rawLine in rawDiff.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = rawLine.hasSuffix("\r") ? String(rawLine.dropLast()) : String(rawLine)
            if line.hasPrefix("diff --git ") {
                inHunk = false
                let (hOld, hNew) = parseGitHeader(line)
                if let p = hNew ?? hOld, orderByPath[p] == nil { orderByPath[p] = idx; idx += 1 }
            } else if line.hasPrefix("@@ -") {
                inHunk = true
            } else if !inHunk, line.hasPrefix("rename to ") {
                let p = cleanGitPath(String(line.dropFirst(10)))
                if !p.isEmpty, orderByPath[p] == nil { orderByPath[p] = idx; idx += 1 }
            } else if !inHunk, line.hasPrefix("+++ ") {
                let raw = stripTimestamp(String(line.dropFirst(4)))
                if raw != "/dev/null" {
                    let p = cleanGitPath(raw)
                    if !p.isEmpty, orderByPath[p] == nil { orderByPath[p] = idx; idx += 1 }
                }
            }
        }
        return files.sorted {
            let l = orderByPath[$0.summary.path] ?? Int.max
            let r = orderByPath[$1.summary.path] ?? Int.max
            return l == r ? $0.summary.path < $1.summary.path : l < r
        }
    }
    #endif

    // MARK: - Local Unified Diff Fallback (SwiftPM & Rust rejection resilience)

    private static func fallbackParseUnifiedDiff(_ rawDiff: String) -> [DiffFileDetail] {
        let rawLines = rawDiff.replacingOccurrences(of: "\r\n", with: "\n").split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var results: [DiffFileDetail] = []
        var oldPath: String?, newPath: String?, renameFrom: String?, renameTo: String?
        var status: DiffFileStatus = .modified, isBinary = false, hunks: [DiffHunkItem] = []
        var adds = 0, dels = 0, hasBlock = false
        var hunkHeader: String?, hunkHeading: String?, lines: [DiffLineItem] = []
        var oldStart = 1, oldCount = 0, newStart = 1, newCount = 0, oldCursor = 1, newCursor = 1, remOld = 0, remNew = 0

        func flushHunk() {
            guard let header = hunkHeader else { return }
            hunks.append(DiffHunkItem(header: header, heading: hunkHeading, oldStart: oldStart, oldCount: oldCount, newStart: newStart, newCount: newCount, lines: lines))
            hunkHeader = nil; hunkHeading = nil; lines = []
        }

        func flushFile() {
            flushHunk()
            defer { oldPath = nil; newPath = nil; renameFrom = nil; renameTo = nil; status = .modified; isBinary = false; hunks = []; adds = 0; dels = 0; hasBlock = false }
            guard hasBlock, let path = (renameTo ?? newPath ?? oldPath), !path.isEmpty else { return }
            let prev = renameFrom ?? oldPath
            results.append(DiffFileDetail(
                summary: DiffFileSummaryItem(path: path, oldPath: (prev != nil && prev != path) ? prev : nil, status: isBinary ? .binary : status, additions: adds, deletions: dels, isBinary: isBinary, isTruncated: false),
                hunks: hunks
            ))
        }

        for line in rawLines {
            if line.hasPrefix("diff --git ") {
                flushFile(); hasBlock = true
                (oldPath, newPath) = parseGitHeader(line); continue
            }
            guard hasBlock else { continue }
            if let parsed = parseHunk(line) {
                flushHunk()
                (hunkHeader, hunkHeading, oldStart, oldCount, newStart, newCount) = parsed
                oldCursor = oldStart; newCursor = newStart; remOld = oldCount; remNew = newCount
                continue
            }
            if hunkHeader == nil {
                if line.hasPrefix("new file mode") { status = .added }
                else if line.hasPrefix("deleted file mode") { status = .deleted }
                else if line.hasPrefix("rename from ") { status = .renamed; renameFrom = cleanGitPath(String(line.dropFirst(12))) }
                else if line.hasPrefix("rename to ") { status = .renamed; renameTo = cleanGitPath(String(line.dropFirst(10))) }
                else if line.hasPrefix("Binary files ") || line == "GIT binary patch" { isBinary = true }
                else if line.hasPrefix("--- ") {
                    let raw = stripTimestamp(String(line.dropFirst(4)))
                    if raw == "/dev/null" { oldPath = nil; status = .added } else { oldPath = cleanGitPath(raw) }
                } else if line.hasPrefix("+++ ") {
                    let raw = stripTimestamp(String(line.dropFirst(4)))
                    if raw == "/dev/null" { newPath = nil; status = .deleted } else { newPath = cleanGitPath(raw) }
                }
                continue
            }
            if line.hasPrefix("\\ No newline") {
                lines.append(DiffLineItem(kind: .noNewline, oldLine: nil, newLine: nil, content: line))
            } else if line.hasPrefix("+") {
                adds += 1; remNew = max(0, remNew - 1)
                lines.append(DiffLineItem(kind: .addition, oldLine: nil, newLine: newCursor, content: String(line.dropFirst())))
                newCursor += 1
            } else if line.hasPrefix("-") {
                dels += 1; remOld = max(0, remOld - 1)
                lines.append(DiffLineItem(kind: .deletion, oldLine: oldCursor, newLine: nil, content: String(line.dropFirst())))
                oldCursor += 1
            } else if line.hasPrefix(" ") || (line.isEmpty && (remOld > 0 || remNew > 0)) {
                remOld = max(0, remOld - 1); remNew = max(0, remNew - 1)
                lines.append(DiffLineItem(kind: .context, oldLine: oldCursor, newLine: newCursor, content: line.isEmpty ? "" : String(line.dropFirst())))
                oldCursor += 1; newCursor += 1
            }
        }
        flushFile()
        return results
    }

    private static func parseHunk(_ line: String) -> (String, String?, Int, Int, Int, Int)? {
        guard line.hasPrefix("@@ -") else { return nil }
        let parts = line.split(separator: " ", maxSplits: 4)
        guard parts.count >= 4, parts[3].hasPrefix("@@") else { return nil }
        func pair(_ token: Substring) -> (Int, Int)? {
            let comps = token.dropFirst().split(separator: ",", maxSplits: 1)
            guard let start = comps.first.flatMap({ Int($0) }) else { return nil }
            return (start, comps.count > 1 ? (Int(comps[1]) ?? 1) : 1)
        }
        guard let (oS, oC) = pair(parts[1]), let (nS, nC) = pair(parts[2]) else { return nil }
        let heading = parts.count > 4 ? String(parts[4]).trimmingCharacters(in: .whitespaces) : nil
        return ("@@ -\(oS),\(oC) +\(nS),\(nC) @@", (heading?.isEmpty == false) ? heading : nil, oS, oC, nS, nC)
    }

    private static func parseGitHeader(_ line: String) -> (String?, String?) {
        let rest = String(line.dropFirst(11))
        if rest.hasPrefix("\""), let sep = rest.range(of: "\" \"") {
            return (cleanGitPath(String(rest[...sep.lowerBound])), cleanGitPath(String(rest[rest.index(after: sep.lowerBound)...])))
        }
        if let sep = rest.range(of: " b/") {
            return (cleanGitPath(String(rest[..<sep.lowerBound])), cleanGitPath(String(rest[rest.index(after: sep.lowerBound)...])))
        }
        let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
        return parts.count == 2 ? (cleanGitPath(parts[0]), cleanGitPath(parts[1])) : (nil, nil)
    }

    private static func stripTimestamp(_ raw: String) -> String { raw.firstIndex(of: "\t").map { String(raw[..<$0]) } ?? raw }

    private static func cleanGitPath(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasPrefix("\""), s.hasSuffix("\""), s.count >= 2 { s = decodeOctalEscapes(String(s.dropFirst().dropLast())) }
        return (s.hasPrefix("a/") || s.hasPrefix("b/")) ? String(s.dropFirst(2)) : s
    }

    private static func decodeOctalEscapes(_ inner: String) -> String {
        let u = Array(inner.utf8); var out: [UInt8] = []; var i = 0
        while i < u.count {
            if u[i] == 0x5C, i + 1 < u.count {
                let n = u[i + 1]
                if i + 3 < u.count, n >= 0x30, n <= 0x33, u[i + 2] >= 0x30, u[i + 2] <= 0x37, u[i + 3] >= 0x30, u[i + 3] <= 0x37 {
                    out.append(((n - 0x30) << 6) | ((u[i + 2] - 0x30) << 3) | (u[i + 3] - 0x30)); i += 4; continue
                }
                let mapped: UInt8 = switch n { case 0x6E: 0x0A; case 0x72: 0x0D; case 0x74: 0x09; default: n }
                out.append(mapped); i += 2; continue
            }
            out.append(u[i]); i += 1
        }
        return String(decoding: out, as: UTF8.self)
    }
}
