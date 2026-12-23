import Foundation

// MARK: - Changed File Classifier (exact port of `packages/goat2-client/src/shared/changedFileKind.ts`)

public enum ReviewChangedFileKind: String, Sendable, Equatable, Hashable {
    case code
    case tests
    case mocks
    case generated
    case docs
}

public enum ReviewChangedFileClassifier {
    private static let generatedFiles: Set<String> = [
        "bun.lock", "bun.lockb", "cargo.lock", "composer.lock", "deno.lock", "flake.lock",
        "gemfile.lock", "go.sum", "gradle.lockfile", "mix.lock", "npm-shrinkwrap.json",
        "package-lock.json", "packages.lock.json", "pipfile.lock", "pnpm-lock.yaml",
        "podfile.lock", "poetry.lock", "pubspec.lock", "uv.lock", "yarn.lock",
    ]
    private static let generatedDirs: Set<String> = ["__generated__", "_generated", "generated"]
    private static let mockDirs: Set<String> = [
        "__fixtures__", "__mocks__", "__snapshots__", "fakes",
        "fixture", "fixtures", "mock", "mocks", "stubs", "testdata",
    ]
    private static let testDirs: Set<String> = [
        "__tests__", "__test__", "cypress", "e2e", "evals", "spec", "specs", "test", "tests",
    ]

    public static func isTestFile(_ path: String) -> Bool {
        let kind = classify(path)
        return kind == .tests || kind == .mocks
    }

    public static func classify(_ path: String) -> ReviewChangedFileKind {
        var segments = path
            .replacingOccurrences(of: "\\", with: "/")
            .split(separator: "/", omittingEmptySubsequences: false)
            .map(String.init)
        let name = segments.popLast() ?? ""
        let dirs = segments.map { $0.lowercased() }
        let inDir: (Set<String>) -> Bool = { set in dirs.contains { set.contains($0) } }

        if generatedFiles.contains(name.lowercased())
            || matches(#"(\.generated\.|\.gen\.|\.g\.dart$|\.pb\.go$|_pb2(_grpc)?\.py$|\.pb\.(cc|h)$|\.min\.(js|css)$|\.(js|css)\.map$)"#, in: name, caseInsensitive: false)
            || inDir(generatedDirs) {
            return .generated
        }
        if matches(#"(\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$)"#, in: name, caseInsensitive: true)
            || matches(#"^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)"#, in: name, caseInsensitive: false)
            || inDir(mockDirs) {
            return .mocks
        }
        if matches(#"(\.(test|spec|e2e|eval|stories)\.[^.]+$|_(test|spec)\.[^.]+$|^test_.+\.py$|^conftest\.py$|^(vitest|jest)\.setup\.[^.]+$)"#, in: name, caseInsensitive: true)
            || matches(#"(Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|php|swift|m)$"#, in: name, caseInsensitive: false)
            || inDir(testDirs) {
            return .tests
        }
        if matches(#"\.(md|mdx|markdown|rst|adoc|txt)$"#, in: name, caseInsensitive: true)
            && !matches(#"^(requirements.*|constraints.*|CMakeLists|robots|llms)\.txt$"#, in: name, caseInsensitive: true) {
            return .docs
        }
        return .code
    }

    private static func matches(_ pattern: String, in text: String, caseInsensitive: Bool) -> Bool {
        let options: NSRegularExpression.Options = caseInsensitive ? [.caseInsensitive] : []
        guard let regex = try? NSRegularExpression(pattern: pattern, options: options) else { return false }
        let range = NSRange(text.startIndex..., in: text)
        return regex.firstMatch(in: text, range: range) != nil
    }
}

// MARK: - Section Menu (RN `apps/mobile/src/features/review/review-section-menu.ts`)

public struct ReviewSectionMenu: Sendable, Equatable {
    public let workingTree: ThreadReviewSectionPayload?
    public let branchChanges: ThreadReviewSectionPayload?
    public let latestTurn: ThreadReviewSectionPayload?
    public let turns: [ThreadReviewSectionPayload]

    public init(
        workingTree: ThreadReviewSectionPayload?,
        branchChanges: ThreadReviewSectionPayload?,
        latestTurn: ThreadReviewSectionPayload?,
        turns: [ThreadReviewSectionPayload]
    ) {
        self.workingTree = workingTree
        self.branchChanges = branchChanges
        self.latestTurn = latestTurn
        self.turns = turns
    }

    public static func build(from sections: [ThreadReviewSectionPayload]) -> ReviewSectionMenu {
        let turns = sections.filter { $0.kind == .turn && $0.unavailableReason == nil }
        return ReviewSectionMenu(
            workingTree: sections.first { $0.kind == .workingTree },
            branchChanges: sections.first { $0.kind == .branchRange && !$0.isCommit },
            latestTurn: turns.first,
            turns: turns
        )
    }
}

// MARK: - Review Comment Selection & Formatting (RN `reviewCommentSelection.ts` & `ReviewCommentComposerSheet.tsx`)

public struct ReviewCommentTarget: Sendable, Equatable, Hashable {
    public let sectionId: String
    public let sectionTitle: String
    public let filePath: String
    public let lines: [ReviewRenderableLineRow]
    public let startIndex: Int
    public let endIndex: Int

    public init(
        sectionId: String,
        sectionTitle: String,
        filePath: String,
        lines: [ReviewRenderableLineRow],
        startIndex: Int,
        endIndex: Int
    ) {
        self.sectionId = sectionId
        self.sectionTitle = sectionTitle
        self.filePath = filePath
        self.lines = lines
        self.startIndex = min(startIndex, endIndex)
        self.endIndex = max(startIndex, endIndex)
    }

    public var isRange: Bool { startIndex != endIndex }

    public var selectedLines: [ReviewRenderableLineRow] {
        guard !lines.isEmpty else { return [] }
        let lower = max(0, min(startIndex, lines.count - 1))
        let upper = max(lower, min(endIndex, lines.count - 1))
        return Array(lines[lower...upper])
    }
}

public struct PendingReviewCommentRange: Sendable, Equatable, Hashable {
    public let sectionId: String
    public let sectionTitle: String
    public let filePath: String
    public let lines: [ReviewRenderableLineRow]
    public let lineIndex: Int
    public let rowId: String

    public init(
        sectionId: String,
        sectionTitle: String,
        filePath: String,
        lines: [ReviewRenderableLineRow],
        lineIndex: Int,
        rowId: String
    ) {
        self.sectionId = sectionId
        self.sectionTitle = sectionTitle
        self.filePath = filePath
        self.lines = lines
        self.lineIndex = lineIndex
        self.rowId = rowId
    }
}

public enum ReviewCommentFormatter {
    public static func buildTarget(
        sectionId: String,
        sectionTitle: String,
        filePath: String,
        lines: [ReviewRenderableLineRow],
        anchorIndex: Int,
        lineIndex: Int
    ) -> ReviewCommentTarget {
        ReviewCommentTarget(
            sectionId: sectionId,
            sectionTitle: sectionTitle,
            filePath: filePath,
            lines: lines,
            startIndex: min(anchorIndex, lineIndex),
            endIndex: max(anchorIndex, lineIndex)
        )
    }

    public static func formatSelectedRangeLabel(_ target: ReviewCommentTarget) -> String {
        let lines = target.selectedLines
        guard let firstLine = lines.first, let lastLine = lines.last else { return "line" }
        let firstNumber = firstLine.unifiedLineNumber
        let lastNumber = lastLine.unifiedLineNumber

        guard let first = firstNumber, let last = lastNumber, first <= last else {
            return lines.count == 1 ? "line" : "\(lines.count) lines"
        }

        let trimmedMarker = firstLine.changeMarker.trimmingCharacters(in: .whitespaces)
        let consistentMarker: String
        if lines.allSatisfy({ $0.change == firstLine.change }) && !trimmedMarker.isEmpty {
            consistentMarker = firstLine.changeMarker
        } else {
            consistentMarker = ""
        }

        if first == last {
            return "\(consistentMarker)\(first)"
        }
        return "\(consistentMarker)\(first) to \(consistentMarker)\(last)"
    }

    public static func selectionLabel(for target: ReviewCommentTarget) -> String {
        let lines = target.selectedLines
        let firstNumber = lines.first?.unifiedLineNumber
        let lastNumber = lines.last?.unifiedLineNumber
        if lines.count == 1 {
            if let firstNumber { return "Line \(firstNumber)" }
            return "File comment"
        }
        if let firstNumber, let lastNumber, firstNumber < lastNumber {
            return "Lines \(firstNumber)-\(lastNumber)"
        }
        return "\(lines.count) lines selected"
    }

    public static func formatCommentContext(target: ReviewCommentTarget, comment: String) -> String {
        // A comment on a file carries its text as Web sends it: the lines themselves, named L12 to L14.
        let isFile = target.sectionId == FileLineComment.sectionID(target.filePath)
        let numbers = isFile ? target.selectedLines.compactMap(\.newLineNumber) : []
        let fileRange = numbers.first.flatMap { first in numbers.last.map { first...max(first, $0) } }
        let rangeLabel = fileRange.map(FileLineComment.rangeLabel) ?? formatSelectedRangeLabel(target)
        let diff = isFile ? target.selectedLines.map(\.content).joined(separator: "\n") : formatSelectedDiff(target)
        let language = isFile ? FileLineComment.fenceLanguage(target.filePath) : "diff"
        let longestBackticks = longestBacktickRun(in: diff)
        let fence = String(repeating: "`", count: max(3, longestBackticks + 1))
        let openingTag = [
            "<review_comment",
            #" sectionId="\#(escapeAttribute(target.sectionId))""#,
            #" sectionTitle="\#(escapeAttribute(target.sectionTitle))""#,
            #" filePath="\#(escapeAttribute(target.filePath))""#,
            #" startIndex="\#(fileRange.map { $0.lowerBound - 1 } ?? target.startIndex)""#,
            #" endIndex="\#(fileRange.map { $0.upperBound - 1 } ?? target.endIndex)""#,
            #" rangeLabel="\#(escapeAttribute(rangeLabel))""#,
            ">",
        ].joined()
        return [
            openingTag,
            comment.trimmingCharacters(in: .whitespacesAndNewlines),
            "\(fence)\(language)",
            diff,
            fence,
            "</review_comment>",
        ].joined(separator: "\n")
    }

    static func formatSelectedDiff(_ target: ReviewCommentTarget) -> String {
        let selectedLines = target.selectedLines
        let oldRange = diffHunkRange(selectedLines, keyPath: \.oldLineNumber)
        let newRange = diffHunkRange(selectedLines, keyPath: \.newLineNumber)
        let diffBody = selectedLines
            .map { "\($0.changeMarker)\($0.content)" }
            .joined(separator: "\n")
        return [
            "@@ -\(oldRange.start),\(oldRange.count) +\(newRange.start),\(newRange.count) @@",
            diffBody.isEmpty ? " " : diffBody,
        ].joined(separator: "\n")
    }

    private static func diffHunkRange(
        _ lines: [ReviewRenderableLineRow],
        keyPath: KeyPath<ReviewRenderableLineRow, Int?>
    ) -> (start: Int, count: Int) {
        let numbered = lines.compactMap { $0[keyPath: keyPath] }
        guard let first = numbered.first else { return (0, 0) }
        return (first, numbered.count)
    }

    private static func longestBacktickRun(in text: String) -> Int {
        var best = 0
        var run = 0
        for ch in text {
            if ch == "`" {
                run += 1
                best = max(best, run)
            } else {
                run = 0
            }
        }
        return best
    }

    private static func escapeAttribute(_ value: String) -> String {
        value
            .replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
    }
}
