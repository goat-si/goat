import Foundation
import UniformTypeIdentifiers

// Durable artifacts on a paired machine, shaped like RN `features/artifacts/artifactsModel.ts`.
// Kinds stay strings: the host may send a kind this app does not know (RN `ArtifactKind` is open).

/// One artifact in the host's list (RN `artifactsModel.ts:7-18`).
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
    /// nil when the list frame carries no pin state.
    public let pinnedCount: Int?

    public init(
        artifactId: String,
        title: String,
        kind: String,
        latestVersion: Int,
        latestVersionId: String,
        updatedAt: Date,
        createdAt: Date,
        starred: Bool = false,
        versionCount: Int? = nil,
        pinnedCount: Int? = nil
    ) {
        self.artifactId = artifactId
        self.title = title
        self.kind = kind
        self.latestVersion = latestVersion
        self.latestVersionId = latestVersionId
        self.updatedAt = updatedAt
        self.createdAt = createdAt
        self.starred = starred
        self.versionCount = versionCount
        self.pinnedCount = pinnedCount
    }
}

/// One stored version (RN `artifactsModel.ts:20-29`).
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
        artifactId: String,
        version: Int,
        versionId: String,
        contentSha256: String,
        rawBytes: Int,
        pinned: Bool,
        change: String,
        createdAt: Date
    ) {
        self.artifactId = artifactId
        self.version = version
        self.versionId = versionId
        self.contentSha256 = contentSha256
        self.rawBytes = rawBytes
        self.pinned = pinned
        self.change = change
        self.createdAt = createdAt
    }
}

/// An artifact with its versions, newest first (RN `artifactsModel.ts:31-35`).
public struct ArtifactDetail: Sendable, Equatable {
    public let artifact: ArtifactRecord
    public let versions: [ArtifactVersionRecord]

    public init(artifact: ArtifactRecord, versions: [ArtifactVersionRecord]) {
        self.artifact = artifact
        self.versions = versions
    }

    public var hasPinnedVersion: Bool { versions.contains(where: \.pinned) }
}

/// The text of one version (RN `artifactsModel.ts:37-41`).
public struct ArtifactText: Sendable, Equatable {
    public let artifact: ArtifactRecord
    public let version: ArtifactVersionRecord
    public let text: String

    public init(artifact: ArtifactRecord, version: ArtifactVersionRecord, text: String) {
        self.artifact = artifact
        self.version = version
        self.text = text
    }
}

/// A restore answer (RN `ArtifactWrite`, `artifactsModel.ts:43-47`).
public struct ArtifactWrite: Sendable, Equatable {
    public let artifact: ArtifactRecord
    public let version: ArtifactVersionRecord

    public init(artifact: ArtifactRecord, version: ArtifactVersionRecord) {
        self.artifact = artifact
        self.version = version
    }
}

/// Where shown text came from. Cached text is never presented as live (RN `artifactsModel.ts:105-119`).
public enum ArtifactSource: Sendable, Equatable {
    case live
    case cached(savedAt: Date)
    case unavailable
}

/// How the viewer shows a kind (RN `viewerFor`, `artifactsModel.ts:121-137`).
public enum ArtifactViewerMode: Sendable, Equatable {
    case sandboxedHTML
    case chart
    case markdown
    case source
}

/// What the pin control of one version does (RN `@goat2/client` `artifactPins.ts`).
public struct ArtifactPinToggle: Sendable, Equatable {
    public enum Action: Sendable, Equatable { case pin, unpin }
    public enum Reason: Sendable, Equatable { case limit, offline }

    public let action: Action
    public let disabled: Bool
    public let reason: Reason?
}

/// The Library list split into Pinned and Recent (RN `artifactsModel.ts:57-62`).
public struct ArtifactListGroups: Sendable, Equatable {
    public let pinned: [ArtifactRecord]
    public let recent: [ArtifactRecord]

    public var isEmpty: Bool { pinned.isEmpty && recent.isEmpty }
}

public enum ArtifactsModel {
    /// The host's cap on pinned versions per artifact (goat2-contracts `ARTIFACT_MAX_PINNED_VERSIONS`).
    public static let maxPinnedVersions = 25

    /// RN kind chips, in order (`ArtifactsBrowser.tsx:887-890`).
    public static let kindFilters: [(value: String, label: String)] = [
        ("all", "All"), ("html", "HTML"), ("markdown", "Markdown"),
        ("svg", "SVG"), ("mermaid", "Mermaid"), ("chart_json", "Chart"), ("code", "Code"),
    ]

    /// RN `kindLabel` (`ArtifactsBrowser.tsx:146-156`).
    public static func kindLabel(_ kind: String) -> String {
        switch kind {
        case "html": return "HTML"
        case "markdown": return "Markdown"
        case "svg": return "SVG"
        case "mermaid": return "Mermaid"
        case "chart_json": return "Chart"
        case "code": return "Code"
        default: return kind
        }
    }

    /// Splits the list into Pinned and Recent. The list frame may carry no pin state, so an artifact
    /// then counts as pinned when this phone has read its versions and one is pinned
    /// (RN `groupArtifacts`, `artifactsModel.ts:64-84`).
    public static func group(
        _ records: [ArtifactRecord],
        pinnedIDs: Set<String>,
        query: String,
        kind: String = "all"
    ) -> ArtifactListGroups {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matching = records
            .filter { needle.isEmpty || $0.title.lowercased().contains(needle) }
            .filter { kind == "all" || $0.kind == kind }
            .sorted { lhs, rhs in
                lhs.updatedAt != rhs.updatedAt
                    ? lhs.updatedAt > rhs.updatedAt
                    : lhs.title.localizedCompare(rhs.title) == .orderedAscending
            }
        func isPinned(_ record: ArtifactRecord) -> Bool {
            if let count = record.pinnedCount { return count > 0 }
            return pinnedIDs.contains(record.artifactId)
        }
        return ArtifactListGroups(pinned: matching.filter(isPinned), recent: matching.filter { !isPinned($0) })
    }

    /// The version a viewer opens: the asked one when it still exists, else the newest (`artifactsModel.ts:90-103`).
    public static func selectVersion(_ versions: [ArtifactVersionRecord], wanted: Int?) -> ArtifactVersionRecord? {
        if let wanted, let hit = versions.first(where: { $0.version == wanted }) { return hit }
        return versions.max(by: { $0.version < $1.version })
    }

    /// RN `artifactPinToggle`: unpin a pinned version, pin another unless the cap is reached.
    public static func pinToggle(_ versions: [ArtifactVersionRecord], version: Int, connected: Bool) -> ArtifactPinToggle {
        let pinned = versions.first(where: { $0.version == version })?.pinned == true
        guard connected else {
            return ArtifactPinToggle(action: pinned ? .unpin : .pin, disabled: true, reason: .offline)
        }
        if pinned { return ArtifactPinToggle(action: .unpin, disabled: false, reason: nil) }
        let atLimit = versions.filter(\.pinned).count >= maxPinnedVersions
        return ArtifactPinToggle(action: .pin, disabled: atLimit, reason: atLimit ? .limit : nil)
    }

    public static func viewerMode(for kind: String) -> ArtifactViewerMode {
        switch kind {
        case "html", "svg": return .sandboxedHTML
        case "chart_json": return .chart
        case "markdown": return .markdown
        // mermaid and code show their source: the sandbox has no network, so no diagram runtime.
        default: return .source
        }
    }

    /// The document the sandbox renders: an SVG is wrapped in a page, HTML runs as written.
    public static func sandboxDocument(kind: String, text: String) -> String {
        guard kind == "svg" else { return text }
        return "<!doctype html><html><body style=\"margin:0;display:flex;justify-content:center\">" + text + "</body></html>"
    }

    /// RN `artifactSymbol` (`artifactsModel.ts:147-162`); `flowchart` is the SF Symbol RN maps too.
    public static func symbol(for kind: String) -> String {
        switch kind {
        case "html": return "globe"
        case "markdown": return "doc.text"
        case "svg": return "photo"
        case "mermaid": return "flowchart"
        case "chart_json": return "chart.bar.xaxis"
        default: return "chevron.left.forwardslash.chevron.right"
        }
    }

    private static let sourceExtensions: Set<String> = [
        "ts", "tsx", "js", "py", "rs", "go", "json", "swift", "kt", "sh", "md", "css", "html", "yaml", "sql",
    ]

    /// RN `artifactLanguage`: a code artifact named `x.swift` reads "swift", else the kind.
    public static func language(kind: String, title: String) -> String {
        guard kind == "code", let dot = title.lastIndex(of: "."), title.index(after: dot) < title.endIndex else {
            return kind
        }
        let ext = title[title.index(after: dot)...].lowercased()
        guard !ext.contains("/"), !ext.contains("\\"), sourceExtensions.contains(ext) else { return kind }
        return ext
    }

    /// The label above source text: the language when it differs from the kind, else the kind label
    /// (`ArtifactsBrowser.tsx:159-163`).
    public static func sourceLabel(kind: String, title: String) -> String {
        let language = language(kind: kind, title: title)
        return language == kind ? kindLabel(kind) : language
    }

    public static func lineNumbers(_ text: String) -> String {
        text.components(separatedBy: "\n").indices.map { String($0 + 1) }.joined(separator: "\n")
    }

    /// Rename accepts 1 to 200 characters without control characters (`ArtifactsBrowser.tsx:497`).
    public static func isValidTitle(_ raw: String) -> Bool {
        let title = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, title.count <= 200 else { return false }
        return !title.unicodeScalars.contains { scalar in
            (0x00...0x1F).contains(scalar.value) || (0x7F...0x9F).contains(scalar.value)
        }
    }

    /// Save-file name: unsafe characters become `_`, at most 100 characters (`ArtifactsBrowser.tsx:113-114`).
    public static func exportFileName(title: String, kind: String) -> String {
        let ext = exportFormat(for: kind).fileExtension
        var name = ""
        var lastWasReplacement = false
        for character in title {
            let safe = character.isLetter || character.isNumber || character == "." || character == "_" || character == "-"
            if safe {
                name.append(character)
                lastWasReplacement = false
            } else if !lastWasReplacement {
                name.append("_")
                lastWasReplacement = true
            }
        }
        name = String(name.prefix(100))
        return (name.isEmpty ? "artifact" : name) + "." + ext
    }

    /// Resolves the canonical export format for an artifact kind (`html`, `markdown`, `svg`, `mermaid`, `chart_json`, `code`).
    public static func exportFormat(for kind: String) -> ArtifactExportFormat {
        switch kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "html": return .html
        case "markdown": return .markdown
        case "svg": return .svg
        case "mermaid": return .mermaid
        case "chart_json": return .chartJSON
        default: return .code
        }
    }

    /// Builds a complete multi-format export descriptor (`fileName`, `mimeType`, `utType`, UTF-8 `data`)
    /// for all 6 canonical artifact formats (`html`, `markdown`, `svg`, `mermaid`, `chart_json`, `code`).
    public static func exportDescriptor(title: String, kind: String, text: String) -> ArtifactExportDescriptor {
        let format = exportFormat(for: kind)
        let normalizedName: String
        if format == .code, let ext = explicitCodeExtension(from: title) {
            let base = exportFileName(title: title, kind: kind)
            if base.hasSuffix(".\(format.fileExtension)") {
                let stem = String(base.dropLast(format.fileExtension.count + 1))
                normalizedName = stem.hasSuffix(".\(ext)") ? stem : "\(stem).\(ext)"
            } else {
                normalizedName = base
            }
        } else {
            normalizedName = exportFileName(title: title, kind: kind)
        }
        return ArtifactExportDescriptor(
            format: format,
            fileName: normalizedName,
            fileExtension: format.fileExtension,
            mimeType: format.mimeType,
            utType: format.utType,
            text: text,
            data: Data(text.utf8)
        )
    }

    private static func explicitCodeExtension(from title: String) -> String? {
        guard let dot = title.lastIndex(of: "."), title.index(after: dot) < title.endIndex else {
            return nil
        }
        let ext = title[title.index(after: dot)...].lowercased()
        guard !ext.contains("/"), !ext.contains("\\"), sourceExtensions.contains(ext) else {
            return nil
        }
        return ext
    }
}

/// Live artifact change notification emitted from `subscribe_artifacts` (`HostFrame::ArtifactUpdated` / `artifact_changed`).
public struct ArtifactChangeEvent: Sendable, Equatable {
    public let machineID: String
    public let artifact: ArtifactRecord
    public let deleted: Bool
    public let cacheEpoch: UInt64

    public init(
        machineID: String,
        artifact: ArtifactRecord,
        deleted: Bool,
        cacheEpoch: UInt64
    ) {
        self.machineID = machineID
        self.artifact = artifact
        self.deleted = deleted
        self.cacheEpoch = cacheEpoch
    }
}

/// Canonical multi-format artifact export kinds (`crates/goat2-contracts/src/artifact.rs` `ArtifactKind`).
public enum ArtifactExportFormat: String, Sendable, Equatable, Hashable, CaseIterable {
    case html = "html"
    case markdown = "markdown"
    case svg = "svg"
    case mermaid = "mermaid"
    case chartJSON = "chart_json"
    case code = "code"

    public var fileExtension: String {
        switch self {
        case .html: return "html"
        case .markdown: return "md"
        case .svg: return "svg"
        case .mermaid: return "mmd"
        case .chartJSON: return "json"
        case .code: return "txt"
        }
    }

    public var mimeType: String {
        switch self {
        case .html: return "text/html; charset=utf-8"
        case .markdown: return "text/markdown; charset=utf-8"
        case .svg: return "image/svg+xml"
        case .mermaid: return "text/plain; charset=utf-8"
        case .chartJSON: return "application/json; charset=utf-8"
        case .code: return "text/plain; charset=utf-8"
        }
    }

    public var utType: UTType {
        switch self {
        case .html: return .html
        case .markdown: return UTType(filenameExtension: "md") ?? .plainText
        case .svg: return .svg
        case .mermaid: return .plainText
        case .chartJSON: return .json
        case .code: return .plainText
        }
    }
}

/// Complete export artifact payload ready for ShareLink / Files export.
public struct ArtifactExportDescriptor: Sendable, Equatable {
    public let format: ArtifactExportFormat
    public let fileName: String
    public let fileExtension: String
    public let mimeType: String
    public let utType: UTType
    public let text: String
    public let data: Data

    public init(
        format: ArtifactExportFormat,
        fileName: String,
        fileExtension: String,
        mimeType: String,
        utType: UTType,
        text: String,
        data: Data
    ) {
        self.format = format
        self.fileName = fileName
        self.fileExtension = fileExtension
        self.mimeType = mimeType
        self.utType = utType
        self.text = text
        self.data = data
    }
}
