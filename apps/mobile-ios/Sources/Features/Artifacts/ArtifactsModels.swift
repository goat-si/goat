import Foundation
import UniformTypeIdentifiers
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public struct ArtifactRecord: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { artifactId }
    public let artifactId: String
    public let title: String
    public let kind: String
    public let latestVersion: Int
    public let latestVersionId: String
    public let updatedAt: Date
    public let createdAt: Date
    public let starred: Bool
    public let versionCount: Int?
    public let pinnedCount: Int?

    public init(
        artifactId: String, title: String, kind: String, latestVersion: Int, latestVersionId: String,
        updatedAt: Date, createdAt: Date, starred: Bool = false, versionCount: Int? = nil, pinnedCount: Int? = nil
    ) {
        self.artifactId = artifactId; self.title = title; self.kind = kind
        self.latestVersion = latestVersion; self.latestVersionId = latestVersionId
        self.updatedAt = updatedAt; self.createdAt = createdAt
        self.starred = starred; self.versionCount = versionCount; self.pinnedCount = pinnedCount
    }
}

public struct ArtifactVersionRecord: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { versionId }
    public let artifactId: String
    public let version: Int
    public let versionId: String
    public let contentSha256: String
    public let rawBytes: Int
    public let pinned: Bool
    public let change: String
    public let createdAt: Date

    public init(
        artifactId: String, version: Int, versionId: String, contentSha256: String,
        rawBytes: Int, pinned: Bool, change: String, createdAt: Date
    ) {
        self.artifactId = artifactId; self.version = version; self.versionId = versionId
        self.contentSha256 = contentSha256; self.rawBytes = rawBytes
        self.pinned = pinned; self.change = change; self.createdAt = createdAt
    }
}

public struct ArtifactDetail: Sendable, Equatable {
    public let artifact: ArtifactRecord
    public let versions: [ArtifactVersionRecord]
    public init(artifact: ArtifactRecord, versions: [ArtifactVersionRecord]) {
        self.artifact = artifact; self.versions = versions
    }
    public var hasPinnedVersion: Bool { versions.contains(where: \.pinned) }
}

public struct ArtifactText: Sendable, Equatable {
    public let artifact: ArtifactRecord
    public let version: ArtifactVersionRecord
    public let text: String
    public init(artifact: ArtifactRecord, version: ArtifactVersionRecord, text: String) {
        self.artifact = artifact; self.version = version; self.text = text
    }
}

public struct ArtifactWrite: Sendable, Equatable {
    public let artifact: ArtifactRecord
    public let version: ArtifactVersionRecord
    public init(artifact: ArtifactRecord, version: ArtifactVersionRecord) {
        self.artifact = artifact; self.version = version
    }
}

public enum ArtifactSource: Sendable, Equatable {
    case live
    case cached(savedAt: Date)
    case unavailable
}

public enum ArtifactViewerMode: Sendable, Equatable {
    case sandboxedHTML, chart, markdown, mermaid, source
}

public struct ArtifactPinToggle: Sendable, Equatable {
    public enum Action: Sendable, Equatable { case pin, unpin }
    public enum Reason: Sendable, Equatable { case limit, offline }
    public let action: Action
    public let disabled: Bool
    public let reason: Reason?
}

public struct ArtifactListGroups: Sendable, Equatable {
    public let pinned: [ArtifactRecord]
    public let recent: [ArtifactRecord]
    public var isEmpty: Bool { pinned.isEmpty && recent.isEmpty }
}

public enum ArtifactsModel {
    public static let maxPinnedVersions = 25

    public static let kindFilters: [(value: String, label: String)] = [
        ("all", "All"), ("html", "HTML"), ("markdown", "Markdown"),
        ("svg", "SVG"), ("mermaid", "Mermaid"), ("chart_json", "Chart"), ("code", "Code"),
    ]

    public static func kindLabel(_ kind: String) -> String {
        switch kind {
        case "html": "HTML"
        case "markdown": "Markdown"
        case "svg": "SVG"
        case "mermaid": "Mermaid"
        case "chart_json": "Chart"
        case "code": "Code"
        default: kind
        }
    }

    public static func group(
        _ records: [ArtifactRecord], pinnedIDs: Set<String>, query: String, kind: String = "all"
    ) -> ArtifactListGroups {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matching = records
            .filter { needle.isEmpty || $0.title.lowercased().contains(needle) }
            .filter { kind == "all" || $0.kind == kind }
            .sorted {
                $0.updatedAt != $1.updatedAt
                    ? $0.updatedAt > $1.updatedAt
                    : $0.title.localizedCompare($1.title) == .orderedAscending
            }
        func isPinned(_ r: ArtifactRecord) -> Bool {
            r.pinnedCount.map { $0 > 0 } ?? pinnedIDs.contains(r.artifactId)
        }
        return ArtifactListGroups(pinned: matching.filter(isPinned), recent: matching.filter { !isPinned($0) })
    }

    public static func selectVersion(_ versions: [ArtifactVersionRecord], wanted: Int?) -> ArtifactVersionRecord? {
        if let wanted, let hit = versions.first(where: { $0.version == wanted }) { return hit }
        return versions.max(by: { $0.version < $1.version })
    }

    public static func pinToggle(_ versions: [ArtifactVersionRecord], version: Int, connected: Bool) -> ArtifactPinToggle {
        let pinned = versions.first(where: { $0.version == version })?.pinned == true
        guard connected else { return ArtifactPinToggle(action: pinned ? .unpin : .pin, disabled: true, reason: .offline) }
        if pinned { return ArtifactPinToggle(action: .unpin, disabled: false, reason: nil) }
        let atLimit = versions.filter(\.pinned).count >= maxPinnedVersions
        return ArtifactPinToggle(action: .pin, disabled: atLimit, reason: atLimit ? .limit : nil)
    }

    public static func viewerMode(for kind: String) -> ArtifactViewerMode {
        // The shared core still answers "source" for a diagram. The app draws it as the chat does.
        if kind == "mermaid" { return .mermaid }
        #if canImport(GoatClientCore)
        switch GoatClientCore.artifactResolveExportSpec(title: "artifact", kind: kind).viewerMode {
        case "sandboxed_html": return .sandboxedHTML
        case "chart": return .chart
        case "markdown": return .markdown
        default: return .source
        }
        #else
        switch kind {
        case "html", "svg": return .sandboxedHTML
        case "chart_json": return .chart
        case "markdown": return .markdown
        default: return .source
        }
        #endif
    }

    public static func sandboxDocument(kind: String, text: String) -> String {
        guard kind == "svg" else { return text }
        return "<!doctype html><html><body style=\"margin:0;display:flex;justify-content:center\">" + text + "</body></html>"
    }

    public static func symbol(for kind: String) -> String {
        switch kind {
        case "html": "globe"
        case "markdown": "doc.text"
        case "svg": "photo"
        case "mermaid": "flowchart"
        case "chart_json": "chart.bar.xaxis"
        default: "chevron.left.forwardslash.chevron.right"
        }
    }

    private static let sourceExtensions: Set<String> = [
        "ts", "tsx", "js", "py", "rs", "go", "json", "swift", "kt", "sh", "md", "css", "html", "yaml", "sql",
    ]

    public static func language(kind: String, title: String) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.artifactResolveExportSpec(title: title, kind: kind).language
        #else
        guard kind == "code", let ext = explicitCodeExtension(from: title) else { return kind }
        return ext
        #endif
    }

    public static func sourceLabel(kind: String, title: String) -> String {
        let lang = language(kind: kind, title: title)
        return lang == kind ? kindLabel(kind) : lang
    }

    public static func lineNumbers(_ text: String) -> String {
        text.components(separatedBy: "\n").indices.map { String($0 + 1) }.joined(separator: "\n")
    }

    public static func isValidTitle(_ raw: String) -> Bool {
        let title = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, title.count <= 200 else { return false }
        return !title.unicodeScalars.contains { (0x00...0x1F).contains($0.value) || (0x7F...0x9F).contains($0.value) }
    }

    public static func exportFileName(title: String, kind: String) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.artifactResolveExportSpec(title: title, kind: kind).filename
        #else
        let ext = exportFormat(for: kind).fileExtension
        var name = ""
        var lastWasReplacement = false
        for character in title {
            let safe = character.isLetter || character.isNumber || character == "." || character == "_" || character == "-"
            if safe { name.append(character); lastWasReplacement = false }
            else if !lastWasReplacement { name.append("_"); lastWasReplacement = true }
        }
        name = String(name.prefix(100))
        return (name.isEmpty ? "artifact" : name) + "." + ext
        #endif
    }

    public static func exportFormat(for kind: String) -> ArtifactExportFormat {
        switch kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "html": .html
        case "markdown": .markdown
        case "svg": .svg
        case "mermaid": .mermaid
        case "chart_json": .chartJSON
        default: .code
        }
    }

    public static func exportDescriptor(title: String, kind: String, text: String) -> ArtifactExportDescriptor {
        let format = exportFormat(for: kind)
        #if canImport(GoatClientCore)
        let spec = GoatClientCore.artifactResolveExportSpec(title: title, kind: kind)
        let fileName = spec.filename
        #else
        let fileName: String
        if format == .code, let ext = explicitCodeExtension(from: title) {
            let base = exportFileName(title: title, kind: kind)
            let suffix = ".\(format.fileExtension)"
            if base.hasSuffix(suffix) {
                let stem = String(base.dropLast(suffix.count))
                fileName = stem.hasSuffix(".\(ext)") ? stem : "\(stem).\(ext)"
            } else {
                fileName = base
            }
        } else {
            fileName = exportFileName(title: title, kind: kind)
        }
        #endif
        return ArtifactExportDescriptor(
            format: format, fileName: fileName, fileExtension: format.fileExtension,
            mimeType: format.mimeType, utType: format.utType, text: text, data: Data(text.utf8)
        )
    }

    private static func explicitCodeExtension(from title: String) -> String? {
        guard let dot = title.lastIndex(of: "."), title.index(after: dot) < title.endIndex else { return nil }
        let ext = title[title.index(after: dot)...].lowercased()
        return (!ext.contains("/") && !ext.contains("\\") && sourceExtensions.contains(ext)) ? ext : nil
    }
}

public struct ArtifactChangeEvent: Sendable, Equatable {
    public let machineID: String
    public let artifact: ArtifactRecord
    public let deleted: Bool
    public let cacheEpoch: UInt64
    public init(machineID: String, artifact: ArtifactRecord, deleted: Bool, cacheEpoch: UInt64) {
        self.machineID = machineID; self.artifact = artifact; self.deleted = deleted; self.cacheEpoch = cacheEpoch
    }
}

public enum ArtifactExportFormat: String, Sendable, Equatable, Hashable, CaseIterable {
    case html = "html", markdown = "markdown", svg = "svg", mermaid = "mermaid", chartJSON = "chart_json", code = "code"

    public var fileExtension: String {
        switch self {
        case .html: "html"
        case .markdown: "md"
        case .svg: "svg"
        case .mermaid: "mmd"
        case .chartJSON: "json"
        case .code: "txt"
        }
    }

    public var mimeType: String {
        switch self {
        case .html: "text/html; charset=utf-8"
        case .markdown: "text/markdown; charset=utf-8"
        case .svg: "image/svg+xml"
        case .mermaid, .code: "text/plain; charset=utf-8"
        case .chartJSON: "application/json; charset=utf-8"
        }
    }

    public var utType: UTType {
        switch self {
        case .html: .html
        case .markdown: UTType(filenameExtension: "md") ?? .plainText
        case .svg: .svg
        case .mermaid, .code: .plainText
        case .chartJSON: .json
        }
    }
}

public struct ArtifactExportDescriptor: Sendable, Equatable {
    public let format: ArtifactExportFormat
    public let fileName: String
    public let fileExtension: String
    public let mimeType: String
    public let utType: UTType
    public let text: String
    public let data: Data

    public init(format: ArtifactExportFormat, fileName: String, fileExtension: String, mimeType: String, utType: UTType, text: String, data: Data) {
        self.format = format; self.fileName = fileName; self.fileExtension = fileExtension
        self.mimeType = mimeType; self.utType = utType; self.text = text; self.data = data
    }
}
