import Foundation

/// Filter pill in Bot Home Files / Library (RN `mobileBotLibraryView.ts`).
public enum GoatBotFilesFilter: String, Sendable, CaseIterable, Hashable {
    case all
    case media
    case files

    public func label(locale: Locale) -> String {
        let ko = GoatSupportedLocale.resolve(from: locale) == .ko
        switch self {
        case .all: return ko ? "전체" : "All"
        case .media: return ko ? "미디어" : "Media"
        case .files: return ko ? "파일" : "Files"
        }
    }

    public var symbolName: String {
        switch self {
        case .all: return "square.stack.3d.up"
        case .media: return "photo"
        case .files: return "doc.text"
        }
    }
}

/// Calendar period heading matching RN `MobileLibraryPeriod` (`today`, `week`, `older`).
public enum GoatBotFilesPeriod: String, Sendable, CaseIterable, Hashable {
    case today
    case week
    case older

    public func label(locale: Locale) -> String {
        let ko = GoatSupportedLocale.resolve(from: locale) == .ko
        switch self {
        case .today: return ko ? "오늘" : "Today"
        case .week: return ko ? "이번 주" : "This week"
        case .older: return ko ? "이전" : "Older"
        }
    }
}

/// File kind derived from extension / artifact kind / MIME type for icons and previews.
public enum GoatBotFileKind: String, Sendable, Equatable, Hashable {
    case image
    case video
    case audio
    case markdown
    case code
    case html
    case document
    case file

    public var symbolName: String {
        switch self {
        case .image: return "photo"
        case .video: return "film"
        case .audio: return "waveform"
        case .markdown: return "doc.richtext"
        case .code: return "chevron.left.forwardslash.chevron.right"
        case .html: return "globe"
        case .document: return "doc.text"
        case .file: return "doc"
        }
    }

    public func label(locale: Locale) -> String {
        let ko = GoatSupportedLocale.resolve(from: locale) == .ko
        switch self {
        case .image: return ko ? "이미지" : "Image"
        case .video: return ko ? "동영상" : "Video"
        case .audio: return ko ? "오디오" : "Audio"
        case .markdown: return "Markdown"
        case .code: return ko ? "코드" : "Code"
        case .html: return "HTML"
        case .document: return ko ? "문서" : "Document"
        case .file: return ko ? "파일" : "File"
        }
    }
}

/// Real bot file entry matching RN `BotArtifactSummary` (`list_bot_artifacts` or hydrated `artifact_list` + `artifact_get`).
public struct GoatBotArtifactFile: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { artifactID ?? relativePath }
    public let relativePath: String
    /// Real file size in bytes when reported by the host (`nil` if unknown — never fabricated as `0`).
    public let sizeBytes: Int64?
    public let modifiedAt: Date
    public let mimeType: String?
    public let artifactID: String?
    public let artifactKind: String?
    public let latestVersion: Int?

    public init(
        relativePath: String,
        sizeBytes: Int64?,
        modifiedAt: Date,
        mimeType: String? = nil,
        artifactID: String? = nil,
        artifactKind: String? = nil,
        latestVersion: Int? = nil
    ) {
        self.relativePath = relativePath
        self.sizeBytes = sizeBytes.map { max(0, $0) }
        self.modifiedAt = modifiedAt
        self.mimeType = mimeType
        self.artifactID = artifactID
        self.artifactKind = artifactKind
        self.latestVersion = latestVersion
    }

    public var fileName: String { GoatBotFilesFormatting.fileName(relativePath) }
    public var folderName: String { GoatBotFilesFormatting.folderName(relativePath) }
    public var isMedia: Bool { GoatBotFilesFormatting.isMedia(relativePath: relativePath, mimeType: mimeType, artifactKind: artifactKind) }
    public var kind: GoatBotFileKind { GoatBotFilesFormatting.classifyKind(relativePath: relativePath, mimeType: mimeType, artifactKind: artifactKind) }
    public var sizeLabel: String? { sizeBytes.map(GoatBotFilesFormatting.sizeLabel) }
}

/// Listing response from `list_bot_artifacts` (or hydrated GOAT 2 artifact store).
public struct GoatBotFilesListing: Sendable, Equatable {
    public let files: [GoatBotArtifactFile]
    public let truncated: Bool
    public let supported: Bool
    public let machineLabel: String

    public init(
        files: [GoatBotArtifactFile],
        truncated: Bool = false,
        supported: Bool = true,
        machineLabel: String = ""
    ) {
        self.files = files
        self.truncated = truncated
        self.supported = supported
        self.machineLabel = machineLabel
    }
}

/// Preview payload loaded when opening a bot file.
public enum GoatBotFilePreview: Sendable, Equatable {
    case text(String, truncated: Bool)
    case image(Data, mimeType: String)
    case unavailable(String)
}

/// Sheet presentation state for previewing a bot file in Bot Home.
public struct GoatBotPresentedFilePreview: Identifiable, Sendable, Equatable {
    public var id: String { file.id }
    public let file: GoatBotArtifactFile
    public let isLoading: Bool
    public let preview: GoatBotFilePreview?
    public let errorMessage: String?

    public init(
        file: GoatBotArtifactFile,
        isLoading: Bool,
        preview: GoatBotFilePreview? = nil,
        errorMessage: String? = nil
    ) {
        self.file = file
        self.isLoading = isLoading
        self.preview = preview
        self.errorMessage = errorMessage
    }
}

/// One period group in Bot Home Files (`Today` / `This week` / `Older`).
public struct GoatBotFilesPeriodGroup: Identifiable, Sendable, Equatable {
    public var id: String { period.rawValue }
    public let period: GoatBotFilesPeriod
    public let files: [GoatBotArtifactFile]

    public init(period: GoatBotFilesPeriod, files: [GoatBotArtifactFile]) {
        self.period = period
        self.files = files
    }
}

/// Pure RN-parity formatting, filtering, and period grouping (`mobileBotLibraryView.ts` + `botArtifacts.ts`).
public enum GoatBotFilesFormatting {
    public static let pageSize = 20

    private static let imageExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "avif", "svg", "bmp", "tif", "tiff",
    ]
    private static let videoExtensions: Set<String> = ["mp4", "mov", "m4v", "webm", "mkv", "avi"]
    private static let audioExtensions: Set<String> = ["mp3", "m4a", "wav", "aac", "flac", "ogg", "opus"]
    private static let markdownExtensions: Set<String> = ["md", "markdown", "mdx"]
    private static let htmlExtensions: Set<String> = ["html", "htm"]
    private static let codeExtensions: Set<String> = [
        "swift", "ts", "tsx", "js", "jsx", "rs", "go", "py", "rb", "kt", "java", "c", "h", "cpp", "cc",
        "json", "yaml", "yml", "toml", "xml", "css", "scss", "sql", "sh", "zsh", "bash", "mmd",
    ]
    private static let docExtensions: Set<String> = ["txt", "pdf", "csv", "log", "rtf", "doc", "docx"]

    public static func fileName(_ relativePath: String) -> String {
        let trimmed = relativePath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let slash = trimmed.lastIndex(of: "/") else { return trimmed }
        return String(trimmed[trimmed.index(after: slash)...])
    }

    public static func folderName(_ relativePath: String) -> String {
        let trimmed = relativePath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let slash = trimmed.lastIndex(of: "/") else { return "" }
        return String(trimmed[..<slash])
    }

    public static func pathExtension(_ relativePath: String) -> String {
        (fileName(relativePath) as NSString).pathExtension.lowercased()
    }

    public static func isMedia(relativePath: String, mimeType: String? = nil, artifactKind: String? = nil) -> Bool {
        if let mime = mimeType?.lowercased() {
            if mime.hasPrefix("image/") || mime.hasPrefix("video/") || mime.hasPrefix("audio/") { return true }
        }
        if artifactKind?.lowercased() == "svg" { return true }
        let ext = pathExtension(relativePath)
        return imageExtensions.contains(ext) || videoExtensions.contains(ext) || audioExtensions.contains(ext)
    }

    public static func classifyKind(relativePath: String, mimeType: String? = nil, artifactKind: String? = nil) -> GoatBotFileKind {
        let ext = pathExtension(relativePath)
        let kindLower = artifactKind?.lowercased() ?? ""
        let mimeLower = mimeType?.lowercased() ?? ""
        if imageExtensions.contains(ext) || kindLower == "svg" || mimeLower.hasPrefix("image/") { return .image }
        if videoExtensions.contains(ext) || mimeLower.hasPrefix("video/") { return .video }
        if audioExtensions.contains(ext) || mimeLower.hasPrefix("audio/") { return .audio }
        if markdownExtensions.contains(ext) || kindLower == "markdown" || mimeLower == "text/markdown" { return .markdown }
        if htmlExtensions.contains(ext) || kindLower == "html" || mimeLower == "text/html" { return .html }
        if codeExtensions.contains(ext) || kindLower == "code" || kindLower == "chart_json" || kindLower == "mermaid" { return .code }
        if docExtensions.contains(ext) || mimeLower.hasPrefix("text/") { return .document }
        return .file
    }

    /// RN `botArtifactSizeLabel` (`packages/client-runtime/src/goatBot/botArtifacts.ts`): human-readable bytes/KB/MB/GB.
    public static func sizeLabel(_ bytes: Int64) -> String {
        let safe = max(0, bytes)
        if safe < 1_024 { return "\(safe) B" }
        let kb = Double(safe) / 1_024.0
        if kb < 1_024.0 { return formatUnit(kb, unit: "KB") }
        let mb = kb / 1_024.0
        if mb < 1_024.0 { return formatUnit(mb, unit: "MB") }
        return formatUnit(mb / 1_024.0, unit: "GB")
    }

    private static func formatUnit(_ value: Double, unit: String) -> String {
        let rounded = (value * 10).rounded() / 10
        if rounded.truncatingRemainder(dividingBy: 1) == 0 {
            return "\(Int(rounded)) \(unit)"
        }
        return String(format: "%.1f %@", rounded, unit)
    }

    public static func filter(
        _ files: [GoatBotArtifactFile],
        by filter: GoatBotFilesFilter,
        query: String
    ) -> [GoatBotArtifactFile] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return files.filter { file in
            let matchesKind: Bool = switch filter {
            case .all: true
            case .media: file.isMedia
            case .files: !file.isMedia
            }
            guard matchesKind else { return false }
            guard !needle.isEmpty else { return true }
            return file.relativePath.lowercased().contains(needle)
        }
    }

    public static func period(for date: Date, now: Date, calendar: Calendar = .current) -> GoatBotFilesPeriod {
        let nowStart = calendar.startOfDay(for: now)
        let fileStart = calendar.startOfDay(for: date)
        let days = calendar.dateComponents([.day], from: fileStart, to: nowStart).day ?? 999
        if days <= 0 { return .today }
        return days <= 6 ? .week : .older
    }

    public static func groupByPeriod(
        _ files: [GoatBotArtifactFile],
        now: Date,
        limit: Int = pageSize,
        calendar: Calendar = .current
    ) -> (groups: [GoatBotFilesPeriodGroup], hiddenCount: Int) {
        let visible = Array(files.prefix(max(0, limit)))
        var buckets: [GoatBotFilesPeriod: [GoatBotArtifactFile]] = [:]
        for file in visible {
            let p = period(for: file.modifiedAt, now: now, calendar: calendar)
            buckets[p, default: []].append(file)
        }
        let ordered: [GoatBotFilesPeriodGroup] = GoatBotFilesPeriod.allCases.compactMap { period in
            guard let list = buckets[period], !list.isEmpty else { return nil }
            return GoatBotFilesPeriodGroup(period: period, files: list)
        }
        return (groups: ordered, hiddenCount: max(0, files.count - visible.count))
    }

    public static func defaultExtension(forArtifactKind kind: String) -> String {
        switch kind.lowercased() {
        case "markdown": return "md"
        case "html": return "html"
        case "svg": return "svg"
        case "mermaid": return "mmd"
        case "chart_json": return "json"
        default: return ""
        }
    }

    public static func defaultMimeType(forArtifactKind kind: String) -> String {
        switch kind.lowercased() {
        case "markdown": return "text/markdown"
        case "html": return "text/html"
        case "svg": return "image/svg+xml"
        case "mermaid": return "text/plain"
        case "chart_json": return "application/json"
        default: return "text/plain"
        }
    }
}
