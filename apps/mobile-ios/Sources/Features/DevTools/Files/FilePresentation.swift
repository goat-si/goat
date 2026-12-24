import Foundation

/// RN `ThreadFilesRouteScreen.tsx:108-118,568-592,948`.
struct FilePresentation: Equatable {
    enum Mode: String, CaseIterable { case preview, source }
    let isMarkdown: Bool
    let isImage: Bool
    let isBrowser: Bool
    let isPDF: Bool
    let isSVG: Bool
    let isVideo: Bool
    let isAudio: Bool
    let delimiter: Character?
    let line: Int?
    let mode: Mode

    var hasModeSwitch: Bool { isMarkdown || (isBrowser && !isPDF) }
    var canToggleMode: Bool { isMarkdown || isBrowser || delimiter != nil }

    init(path: String, line: Int?) {
        let ext = (path as NSString).pathExtension.lowercased()
        isMarkdown = ["md", "mdx", "markdown", "mdown", "mkd"].contains(ext)
        isImage = ["avif", "bmp", "gif", "ico", "heic", "heif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp"].contains(ext)
        isBrowser = ["htm", "html", "pdf"].contains(ext)
        isPDF = ext == "pdf"
        isSVG = ext == "svg"
        isVideo = ["avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm"].contains(ext)
        isAudio = ["mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "webm-audio", "weba"].contains(ext)
        // RN `filePreviewDelimiter` (`delimitedPreview.ts`), one implementation with the table parser.
        delimiter = filePreviewDelimiter(name: path)
        self.line = line.flatMap { $0 > 0 ? $0 : nil }
        let previewable = isMarkdown || isImage || isBrowser || isVideo || isAudio || delimiter != nil
        // A line points at the text, so a file that is text opens as such.
        let isText = isMarkdown || isSVG || delimiter != nil || (isBrowser && !isPDF)
        mode = previewable && !(self.line != nil && isText) ? .preview : .source
    }

    /// Exact RN `fileHeaderSubtitle(projectName, relativePath)` (`filePath.ts:171-177`):
    /// - `README.md` in `goat-mobile-demo` -> `"goat-mobile-demo"` (Screenshot 5)
    /// - `src/pairing.ts` in `goat-mobile-demo` -> `"goat-mobile-demo · src"` (Screenshot 6)
    /// - `/abs/dir/file.ts` -> `"/abs/dir"`
    static func headerSubtitle(projectName: String?, relativePath: String) -> String {
        let normalized = relativePath.trimmingCharacters(in: .whitespacesAndNewlines)
        let isAbsolute = normalized.hasPrefix("/") || Self.isWindowsAbsolutePath(normalized)
        let lastSlash = normalized.lastIndex(of: "/")
        let lastBackslash = normalized.lastIndex(of: "\\")
        let separatorIndex: String.Index? = switch (lastSlash, lastBackslash) {
        case let (a?, b?): max(a, b)
        case let (a?, nil): a
        case let (nil, b?): b
        case (nil, nil): nil
        }
        let parentDir = separatorIndex.map { String(normalized[..<$0]) } ?? ""
        if isAbsolute {
            return parentDir
        }
        let parts = [projectName?.trimmingCharacters(in: .whitespacesAndNewlines), parentDir]
            .compactMap { $0 }
            .filter { !$0.isEmpty }
        return parts.joined(separator: " · ")
    }

    /// Strips a leading YAML frontmatter block (`---\n...\n---`), handling optional UTF-8 BOM and trailing
    /// spaces/tabs on the opening delimiter matching RN `@goat2/client` `maskMarkdownFrontmatter`.
    static func maskMarkdownFrontmatter(_ markdown: String) -> String {
        var normalized = markdown
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        if normalized.hasPrefix("\u{FEFF}") {
            normalized.removeFirst()
        }
        guard let firstNewline = normalized.firstIndex(of: "\n") else { return markdown }
        let openingLine = normalized[..<firstNewline]
        guard openingLine.hasPrefix("---"),
              openingLine.dropFirst(3).allSatisfy({ $0 == " " || $0 == "\t" }) else {
            return markdown
        }
        var cursor = normalized.index(after: firstNewline)
        while cursor < normalized.endIndex {
            let lineEnd = normalized[cursor...].firstIndex(of: "\n") ?? normalized.endIndex
            let line = normalized[cursor..<lineEnd].trimmingCharacters(in: .whitespaces)
            if line == "---" || line == "..." {
                let after = lineEnd < normalized.endIndex ? normalized.index(after: lineEnd) : lineEnd
                return String(normalized[after...])
            }
            cursor = lineEnd < normalized.endIndex ? normalized.index(after: lineEnd) : lineEnd
        }
        return markdown
    }

    private static func isWindowsAbsolutePath(_ path: String) -> Bool {
        let chars = Array(path)
        guard chars.count >= 3 else { return false }
        return chars[0].isLetter && chars[1] == ":" && (chars[2] == "\\" || chars[2] == "/")
    }
}
