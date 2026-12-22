import Foundation

// MARK: - Raw patch index

/// How git changed a file (DiffFileChangeType, crates/goat2-contracts/src/vcs.rs).
public enum ThreadDiffChangeType: String, Sendable, Equatable {
    case change
    case renamePure = "rename-pure"
    case renameChanged = "rename-changed"
    case new
    case deleted
}

/// One hunk exactly as git printed it. The body stays bytes, so a carriage return and the
/// "\ No newline at end of file" marker survive, which the rendered rows drop.
struct ThreadReviewRawHunk: Sendable, Equatable {
    let oldStart: Int
    let oldCount: Int
    let newStart: Int
    let newCount: Int
    let heading: String
    let body: [UInt8]

    /// First line after this hunk on each side. A side without lines names the line before it.
    var oldFirst: Int { oldCount == 0 ? oldStart + 1 : oldStart }
    var newFirst: Int { newCount == 0 ? newStart + 1 : newStart }
    var oldEnd: Int { oldFirst + oldCount }
    var newEnd: Int { newFirst + newCount }

    /// The host sends patch text as UTF-8 with U+FFFD for bytes it could not decode. Applying that text
    /// would write the replacement characters into the file.
    var hasUndecodableText: Bool { ThreadReviewPatchIndex.containsReplacementCharacter(body) }
}

struct ThreadReviewRawFile: Sendable, Equatable {
    var path: String?
    var oldPath: String?
    var changeType: ThreadDiffChangeType = .change
    var isBinary = false
    var isSpecialMode = false
    var isMalformed = false
    /// Every spelling a diff parser may show for this path (git quotes non-ASCII names).
    var displayPaths: Set<String> = []
    var hunks: [ThreadReviewRawHunk] = []

    /// Only an edited regular file has hunks git can stage or revert alone (WEB/changes/hunkActions.ts fileHunkActions).
    var allowsHunkPatches: Bool {
        guard changeType == .change, !isBinary, !isSpecialMode, !isMalformed, !hunks.isEmpty, let path else { return false }
        return path == oldPath && Self.isPatchablePath(path)
    }

    /// The host's checked_path rules (crates/goat2-host-forge/src/forge/git_actions/apply_patch.rs:96).
    static func isPatchablePath(_ path: String) -> Bool {
        guard !path.isEmpty, !path.hasPrefix("/"), !path.contains("\u{FFFD}"),
              !path.unicodeScalars.contains(where: { $0 == "\"" || $0 == "\\" || $0 == ":" || $0.properties.generalCategory == .control })
        else { return false }
        return path.split(separator: "/", omittingEmptySubsequences: false).allSatisfy { segment in
            !segment.isEmpty && segment != "." && segment != ".." && segment.lowercased() != ".git"
        }
    }
}

/// The files and hunks of a unified diff, read from its bytes.
struct ThreadReviewPatchIndex: Sendable, Equatable {
    /// What the host puts after a patch it cut at the size limit (CHECKPOINT_DIFF_TRUNCATED_MARKER, checkpoint/diff.rs:27).
    private static let truncationMarker = "\n\n[truncated]"

    let files: [ThreadReviewRawFile]

    init(diff: String) {
        var parser = Parser()
        let isCut = diff.hasSuffix(Self.truncationMarker)
        let text = isCut ? diff.dropLast(Self.truncationMarker.count) : diff[...]
        var lines = text.utf8.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false)
        // The text after the final newline is not a line, and must not complete a hunk that was cut short.
        // In a cut patch it is the start of a line whose rest is missing.
        if isCut || lines.last?.isEmpty == true { lines.removeLast() }
        for line in lines {
            parser.consume(Array(line))
        }
        files = parser.finish()
    }

    /// The raw file behind a rendered one: same position in the patch, same name, same hunks.
    func rawFile(for file: ReviewRenderableFile) -> ThreadReviewRawFile? {
        guard let ordinal = Self.ordinal(of: file), files.indices.contains(ordinal) else { return nil }
        let raw = files[ordinal]
        guard raw.displayPaths.contains(file.path) else { return nil }
        // A path listed twice (a type change) has no single meaning.
        guard files.filter({ $0.path == raw.path }).count == 1 else { return nil }
        let headers = file.rows.compactMap { row -> String? in
            if case .hunk(let hunk) = row { return hunk.header }
            return nil
        }
        guard headers == raw.hunks.map(Self.renderedHeader) else { return nil }
        return raw
    }

    func files(at path: String) -> [ThreadReviewRawFile] {
        files.filter { $0.path == path || $0.oldPath == path }
    }

    /// ReviewDiffParser ids are "<section>:f<ordinal>:<path>".
    static func ordinal(of file: ReviewRenderableFile) -> Int? {
        let suffix = ":" + file.path
        guard file.id.hasSuffix(suffix) else { return nil }
        let head = file.id.dropLast(suffix.count)
        guard let marker = head.range(of: ":f", options: .backwards) else { return nil }
        return Int(head[marker.upperBound...])
    }

    static func renderedHeader(_ hunk: ThreadReviewRawHunk) -> String {
        "@@ -\(hunk.oldStart),\(hunk.oldCount) +\(hunk.newStart),\(hunk.newCount) @@"
    }

    static func containsReplacementCharacter(_ bytes: [UInt8]) -> Bool {
        guard bytes.count >= 3 else { return false }
        return (0...(bytes.count - 3)).contains { bytes[$0] == 0xEF && bytes[$0 + 1] == 0xBF && bytes[$0 + 2] == 0xBD }
    }
}

// MARK: - Single hunk patches

enum ThreadReviewHunkPatch {
    /// A patch of one hunk. git apply starts looking for the text at the line the header names, so both sides
    /// name the line where the hunk sits in the file being changed (host build_section_patch, apply_patch.rs:492-563).
    /// Stage changes the index: pass indexShift, the lines staged hunks above it added there.
    static func make(
        file: ThreadReviewRawFile, hunk: ThreadReviewRawHunk, action: GitPatchApplyAction, indexShift: Int = 0
    ) -> String? {
        guard file.allowsHunkPatches, let path = file.path, !hunk.hasUndecodableText else { return nil }
        let oldStart: Int
        let newStart: Int
        switch action {
        case .stage, .reapply:
            oldStart = hunk.oldStart + indexShift
            newStart = start(of: hunk.newCount, matching: oldStart, count: hunk.oldCount)
        case .unstage, .revert:
            newStart = hunk.newStart
            oldStart = start(of: hunk.oldCount, matching: newStart, count: hunk.newCount)
        }
        guard oldStart >= 0, newStart >= 0 else { return nil }
        // git ends a name that holds a space with a tab.
        let end = path.contains(" ") ? "\t" : ""
        let header = "diff --git a/\(path) b/\(path)\n--- a/\(path)\(end)\n+++ b/\(path)\(end)\n"
            + "@@ -\(oldStart),\(hunk.oldCount) +\(newStart),\(hunk.newCount) @@\(hunk.heading)\n"
        return header + String(decoding: hunk.body, as: UTF8.self) + "\n"
    }

    /// The start of one side when the other starts at the given line. A side without lines names the line before.
    private static func start(of count: Int, matching other: Int, count otherCount: Int) -> Int {
        let first = otherCount == 0 ? other + 1 : other
        return count == 0 ? first - 1 : first
    }

    /// Where an uncommitted hunk sits in the index, as a shift from its HEAD line. Nil when part of it is staged
    /// already: staging it again could land on an identical block elsewhere in the file.
    static func indexShift(for hunk: ThreadReviewRawHunk, stagedHunks: [ThreadReviewRawHunk]) -> Int? {
        var shift = 0
        for staged in stagedHunks {
            if staged.oldEnd <= hunk.oldFirst, !(staged.oldCount == 0 && staged.oldFirst == hunk.oldFirst) {
                shift += staged.newCount - staged.oldCount
            } else if staged.oldFirst < hunk.oldEnd || staged.oldFirst == hunk.oldFirst {
                return nil
            }
        }
        return shift
    }
}

// MARK: - Parser

private extension ThreadReviewPatchIndex {
    struct Parser {
        private var files: [ThreadReviewRawFile] = []
        private var current: ThreadReviewRawFile?
        private var header: (oldStart: Int, oldCount: Int, newStart: Int, newCount: Int, heading: String)?
        private var body: [UInt8] = []
        private var oldLeft = 0
        private var newLeft = 0

        mutating func consume(_ line: [UInt8]) {
            if header != nil {
                if oldLeft > 0 || newLeft > 0 {
                    consumeBody(line)
                    return
                }
                if line.first == UInt8(ascii: "\\") {
                    append(line)
                    return
                }
                closeHunk()
            }
            let text = String(decoding: line, as: UTF8.self)
            if text.hasPrefix("diff --git ") {
                closeFile()
                current = ThreadReviewRawFile()
            } else if current != nil {
                consumeHeader(text)
            }
        }

        mutating func finish() -> [ThreadReviewRawFile] {
            // A hunk the size limit cut short is not a whole change, so it is left out.
            if header != nil, oldLeft == 0, newLeft == 0 { closeHunk() } else { dropHunk() }
            closeFile()
            return files
        }

        private mutating func consumeBody(_ line: [UInt8]) {
            switch line.first {
            case UInt8(ascii: "-"): oldLeft -= 1
            case UInt8(ascii: "+"): newLeft -= 1
            case UInt8(ascii: " "), nil:
                oldLeft -= 1
                newLeft -= 1
            case UInt8(ascii: "\\"): break
            default:
                current?.isMalformed = true
                dropHunk()
                return
            }
            guard oldLeft >= 0, newLeft >= 0 else {
                current?.isMalformed = true
                dropHunk()
                return
            }
            append(line)
        }

        private mutating func append(_ line: [UInt8]) {
            if !body.isEmpty { body.append(UInt8(ascii: "\n")) }
            // An empty context line keeps its leading space in a patch.
            body.append(contentsOf: line.isEmpty ? [UInt8(ascii: " ")] : line)
        }

        private mutating func closeHunk() {
            guard let header else { return }
            current?.hunks.append(ThreadReviewRawHunk(
                oldStart: header.oldStart, oldCount: header.oldCount,
                newStart: header.newStart, newCount: header.newCount,
                heading: header.heading, body: body
            ))
            dropHunk()
        }

        private mutating func dropHunk() {
            header = nil
            body = []
            oldLeft = 0
            newLeft = 0
        }

        private mutating func closeFile() {
            closeHunkIfComplete()
            guard var file = current else { return }
            current = nil
            if file.path == nil { file.path = file.oldPath }
            if file.oldPath == nil { file.oldPath = file.path }
            if let path = file.path { file.displayPaths.insert(path) }
            if file.changeType == .renamePure, !file.hunks.isEmpty { file.changeType = .renameChanged }
            files.append(file)
        }

        private mutating func closeHunkIfComplete() {
            if header != nil, oldLeft == 0, newLeft == 0 { closeHunk() } else { dropHunk() }
        }

        private mutating func consumeHeader(_ text: String) {
            if text.hasPrefix("@@ ") {
                openHunk(text)
            } else if text.hasPrefix("--- ") {
                setPath(String(text.dropFirst(4)), prefix: "a/", isNew: false)
            } else if text.hasPrefix("+++ ") {
                setPath(String(text.dropFirst(4)), prefix: "b/", isNew: true)
            } else if text.hasPrefix("new file mode ") {
                current?.changeType = .new
                noteMode(text)
            } else if text.hasPrefix("deleted file mode ") {
                current?.changeType = .deleted
                noteMode(text)
            } else if text.hasPrefix("old mode ") || text.hasPrefix("new mode ") || text.hasPrefix("index ") {
                noteMode(text)
            } else if text.hasPrefix("rename from ") || text.hasPrefix("copy from ") {
                current?.changeType = .renamePure
                setPath(String(text.drop { $0 != " " }.dropFirst(6)), prefix: "", isNew: false)
            } else if text.hasPrefix("rename to ") || text.hasPrefix("copy to ") {
                current?.changeType = .renamePure
                setPath(String(text.drop { $0 != " " }.dropFirst(4)), prefix: "", isNew: true)
            } else if text.hasPrefix("Binary files ") || text.hasPrefix("GIT binary patch") {
                current?.isBinary = true
            }
        }

        /// Symlinks and submodules have no text hunks to apply.
        private mutating func noteMode(_ text: String) {
            let mode = text.split(separator: " ").last ?? ""
            if mode == "120000" || mode == "160000" { current?.isSpecialMode = true }
        }

        private mutating func setPath(_ raw: String, prefix: String, isNew: Bool) {
            let field = raw.hasPrefix("\"") ? raw : String(raw.prefix { $0 != "\t" })
            if field == "/dev/null" {
                current?.changeType = isNew ? .deleted : .new
                return
            }
            let decoded = Self.unquoted(field)
            guard decoded.hasPrefix(prefix) else {
                current?.isMalformed = true
                return
            }
            let path = String(decoded.dropFirst(prefix.count))
            if isNew { current?.path = path } else { current?.oldPath = path }
            if isNew || current?.changeType == .deleted {
                let bare = field.trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                current?.displayPaths.formUnion([
                    path, field, bare, bare.hasPrefix(prefix) ? String(bare.dropFirst(prefix.count)) : bare,
                ])
            }
        }

        /// git quotes a name with non-ASCII bytes as "\355\225\234.txt" unless core.quotepath is off.
        private static func unquoted(_ field: String) -> String {
            guard field.count >= 2, field.hasPrefix("\""), field.hasSuffix("\"") else { return field }
            let bytes = Array(field.utf8.dropFirst().dropLast())
            var out: [UInt8] = []
            var index = 0
            let escapes: [UInt8: UInt8] = [
                UInt8(ascii: "a"): 7, UInt8(ascii: "b"): 8, UInt8(ascii: "t"): 9, UInt8(ascii: "n"): 10,
                UInt8(ascii: "v"): 11, UInt8(ascii: "f"): 12, UInt8(ascii: "r"): 13,
                UInt8(ascii: "\""): 34, UInt8(ascii: "\\"): 92,
            ]
            while index < bytes.count {
                guard bytes[index] == UInt8(ascii: "\\"), index + 1 < bytes.count else {
                    out.append(bytes[index])
                    index += 1
                    continue
                }
                let digits = bytes[(index + 1)...].prefix(3)
                if digits.count == 3, digits.allSatisfy({ (48...55).contains($0) }),
                   let value = UInt8(String(decoding: digits, as: UTF8.self), radix: 8) {
                    out.append(value)
                    index += 4
                } else if let escaped = escapes[bytes[index + 1]] {
                    out.append(escaped)
                    index += 2
                } else {
                    return field
                }
            }
            return String(decoding: out, as: UTF8.self)
        }

        private mutating func openHunk(_ text: String) {
            guard let close = text.range(of: " @@", range: text.index(text.startIndex, offsetBy: 3)..<text.endIndex) else {
                current?.isMalformed = true
                return
            }
            let ranges = text[text.index(text.startIndex, offsetBy: 3)..<close.lowerBound].split(separator: " ")
            guard ranges.count == 2, ranges[0].hasPrefix("-"), ranges[1].hasPrefix("+"),
                  let old = Self.range(ranges[0].dropFirst()), let new = Self.range(ranges[1].dropFirst()) else {
                current?.isMalformed = true
                return
            }
            header = (old.start, old.count, new.start, new.count, String(text[close.upperBound...]))
            body = []
            oldLeft = old.count
            newLeft = new.count
        }

        private static func range(_ text: Substring) -> (start: Int, count: Int)? {
            let parts = text.split(separator: ",")
            guard let first = parts.first, let start = Int(first), start >= 0, parts.count <= 2 else { return nil }
            guard parts.count == 2 else { return (start, 1) }
            guard let count = Int(parts[1]), count >= 0 else { return nil }
            return (start, count)
        }
    }
}
