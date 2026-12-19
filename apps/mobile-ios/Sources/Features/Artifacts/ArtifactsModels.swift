import Foundation

/// Shared GOAT artifact constants synced with `@goat2/client` and `goat2-contracts`.
public enum GoatArtifactConstants {
    /// Maximum number of pinned versions per artifact (`ARTIFACT_MAX_PINNED_VERSIONS` in `goat2-contracts`).
    public static let maxPinnedVersions: Int = 25
    /// Maximum title length accepted by the host (`renameArtifact`).
    public static let maxTitleLength: Int = 200
    /// Runtime prefix identifying a remote-machine thread (`REMOTE_MACHINE_ID_PREFIX`).
    public static let remoteMachineThreadPrefix: String = "goat2-remote:"
}

/// Canonical GOAT artifact content kinds (1:1 parity with RN `ArtifactKind`).
public enum GoatArtifactKind: String, Sendable, Equatable, Hashable, CaseIterable, Codable, Identifiable {
    case html = "html"
    case markdown = "markdown"
    case svg = "svg"
    case mermaid = "mermaid"
    case chartJson = "chart_json"
    case code = "code"

    public var id: String { rawValue }

    public var displayLabel: String {
        switch self {
        case .html: return "HTML"
        case .markdown: return "Markdown"
        case .svg: return "SVG"
        case .mermaid: return "Mermaid"
        case .chartJson: return "Chart"
        case .code: return "Code"
        }
    }

    /// Monochrome geometric SF Symbol matching Recessed Precision (`ICON-SYSTEM-01`, `PHIL-03`).
    public var sfSymbol: String {
        switch self {
        case .html: return "globe"
        case .markdown: return "doc.text"
        case .svg: return "square.on.circle"
        case .mermaid: return "point.3.connected.trianglepath.dotted"
        case .chartJson: return "chart.bar"
        case .code: return "chevron.left.forwardslash.chevron.right"
        }
    }

    public var fileExtension: String {
        switch self {
        case .html: return "html"
        case .markdown: return "md"
        case .svg: return "svg"
        case .mermaid: return "mmd"
        case .chartJson: return "json"
        case .code: return "txt"
        }
    }

    public var defaultViewerMode: GoatArtifactViewerMode {
        switch self {
        case .html, .svg:
            return .sandboxedHTML
        case .chartJson:
            return .chart
        case .markdown:
            return .markdown
        case .mermaid:
            return .mermaid
        case .code:
            return .source
        }
    }

    private static let recognizedSourceExtensions: Set<String> = [
        "ts", "tsx", "js", "py", "rs", "go", "json", "swift",
        "kt", "sh", "md", "css", "html", "yaml", "sql",
    ]

    /// Resolves source language label from a code artifact's filename extension (mirrors RN `artifactLanguage`).
    public func sourceLanguage(forTitle title: String) -> String {
        guard self == .code else { return displayLabel }
        let ext = (title as NSString).pathExtension.lowercased()
        if !ext.isEmpty, Self.recognizedSourceExtensions.contains(ext) {
            return ext
        }
        return displayLabel
    }
}

/// Filter options for the Artifacts Browser kind rail (`All` + 6 canonical kinds).
public enum GoatArtifactKindFilter: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case all = "all"
    case html = "html"
    case markdown = "markdown"
    case svg = "svg"
    case mermaid = "mermaid"
    case chartJson = "chart_json"
    case code = "code"

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .all: return "All"
        case .html: return GoatArtifactKind.html.displayLabel
        case .markdown: return GoatArtifactKind.markdown.displayLabel
        case .svg: return GoatArtifactKind.svg.displayLabel
        case .mermaid: return GoatArtifactKind.mermaid.displayLabel
        case .chartJson: return GoatArtifactKind.chartJson.displayLabel
        case .code: return GoatArtifactKind.code.displayLabel
        }
    }

    public var artifactKind: GoatArtifactKind? {
        switch self {
        case .all: return nil
        case .html: return .html
        case .markdown: return .markdown
        case .svg: return .svg
        case .mermaid: return .mermaid
        case .chartJson: return .chartJson
        case .code: return .code
        }
    }
}

/// How an artifact renders in Preview mode (mirrors RN `viewerFor` plus native Mermaid pluggability).
public enum GoatArtifactViewerMode: String, Sendable, Equatable, Hashable {
    case sandboxedHTML
    case chart
    case markdown
    case mermaid
    case source
}

/// Segmented display mode inside `ArtifactViewerView`.
public enum GoatArtifactViewerTab: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case preview = "Preview"
    case source = "Source"

    public var id: String { rawValue }
    public var title: String { rawValue }
}

/// Single immutable version snapshot of a GOAT artifact (mirrors RN `ArtifactVersionRecord`).
public struct GoatArtifactVersion: Sendable, Equatable, Hashable, Codable, Identifiable {
    public var id: String { versionId }
    public let version: Int
    public let versionId: String
    public let content: String
    public let contentSha256: String
    public let rawBytes: Int
    public let changeSummary: String
    public let isPinned: Bool
    public let createdAt: Date

    public init(
        version: Int,
        versionId: String,
        content: String,
        contentSha256: String = "",
        rawBytes: Int? = nil,
        changeSummary: String = "Updated",
        isPinned: Bool = false,
        createdAt: Date
    ) {
        self.version = version
        self.versionId = versionId
        self.content = content
        self.contentSha256 = contentSha256
        self.rawBytes = rawBytes ?? content.utf8.count
        self.changeSummary = changeSummary
        self.isPinned = isPinned
        self.createdAt = createdAt
    }
}

/// Full GOAT artifact record with version history, active version pointer, bookmark, and origin metadata.
public struct GoatArtifactRecord: Sendable, Equatable, Hashable, Codable, Identifiable {
    public let id: String
    public var title: String
    public let kind: GoatArtifactKind
    public var version: Int
    public var latestVersion: Int
    public var versionHistory: [GoatArtifactVersion]
    public var content: String
    public let threadId: String?
    public let machineName: String
    public var updatedAt: Date
    public var isPinned: Bool
    public var isPromoted: Bool
    public var isStarred: Bool

    public init(
        id: String,
        title: String,
        kind: GoatArtifactKind,
        version: Int,
        latestVersion: Int? = nil,
        versionHistory: [GoatArtifactVersion] = [],
        content: String,
        threadId: String? = nil,
        machineName: String,
        updatedAt: Date,
        isPinned: Bool = false,
        isPromoted: Bool = false,
        isStarred: Bool = false
    ) {
        self.id = id
        self.title = title
        self.kind = kind
        self.version = version
        self.latestVersion = max(latestVersion ?? version, version)
        self.versionHistory = versionHistory.sorted { $0.version > $1.version }
        self.content = content
        self.threadId = threadId
        self.machineName = machineName
        self.updatedAt = updatedAt
        self.isPinned = isPinned
        self.isPromoted = isPromoted
        self.isStarred = isStarred
    }

    /// Sorted newest-first version list.
    public var sortedVersions: [GoatArtifactVersion] {
        versionHistory.sorted { $0.version > $1.version }
    }

    /// Resolves the requested version or falls back to the highest available version (mirrors RN `selectVersion`).
    public func selectVersion(_ wanted: Int?) -> GoatArtifactVersion? {
        if let wanted, let hit = versionHistory.first(where: { $0.version == wanted }) {
            return hit
        }
        return versionHistory.max(by: { $0.version < $1.version })
    }

    public var activeVersionRecord: GoatArtifactVersion? {
        selectVersion(version)
    }

    public var resolvedContent: String {
        activeVersionRecord?.content ?? content
    }

    public var isViewingLatest: Bool {
        version == latestVersion
    }

    public var versionCount: Int {
        max(versionHistory.count, latestVersion)
    }

    public var hasPinnedVersion: Bool {
        isPinned || versionHistory.contains(where: \.isPinned)
    }

    public var pinnedVersionCount: Int {
        versionHistory.filter(\.isPinned).count
    }

    /// Returns a copy pointed at `targetVersion` (or latest if missing) with updated `content`.
    public func withSelectedVersion(_ targetVersion: Int) -> GoatArtifactRecord {
        var copy = self
        if let matched = selectVersion(targetVersion) {
            copy.version = matched.version
            copy.content = matched.content
        }
        return copy
    }

    /// Safe export filename matching RN `saveArtifactFile` sanitization.
    public var sanitizedExportFilename: String {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "._-"))
        let cleaned = String(title.unicodeScalars.map { allowed.contains($0) ? Character($0) : "_" })
            .trimmingCharacters(in: CharacterSet(charactersIn: "_"))
        let base = cleaned.isEmpty ? "artifact" : String(cleaned.prefix(100))
        return "\(base).\(kind.fileExtension)"
    }

    /// Compact deterministic relative timestamp for 13pt row subtitles.
    public func formattedRelativeTime(referenceDate: Date = Date()) -> String {
        let seconds = max(0, Int(referenceDate.timeIntervalSince(updatedAt)))
        if seconds < 60 { return "Just now" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes)m ago" }
        let hours = minutes / 60
        if hours < 24 { return "\(hours)h ago" }
        let days = hours / 24
        if days < 30 { return "\(days)d ago" }
        let months = days / 30
        return "\(months)mo ago"
    }

    /// Compact 13pt subtitle matching RN inset-grouped row density: `Kind · vN · time`.
    public func subtitleSummary(referenceDate: Date = Date()) -> String {
        [
            kind.displayLabel,
            "v\(latestVersion)",
            formattedRelativeTime(referenceDate: referenceDate),
        ].joined(separator: " · ")
    }
}

/// Grouped browser sections matching RN `ArtifactListGroups`.
public struct GoatArtifactListGroups: Sendable, Equatable {
    public let pinned: [GoatArtifactRecord]
    public let recent: [GoatArtifactRecord]

    public init(pinned: [GoatArtifactRecord], recent: [GoatArtifactRecord]) {
        self.pinned = pinned
        self.recent = recent
    }

    public var isEmpty: Bool {
        pinned.isEmpty && recent.isEmpty
    }

    public var totalCount: Int {
        pinned.count + recent.count
    }

    public var allItems: [GoatArtifactRecord] {
        pinned + recent
    }
}

/// Pure deterministic filtering and Pinned/Recent grouping (mirrors RN `groupArtifacts`).
public enum GoatArtifactCatalogFilter {
    public static func group(
        records: [GoatArtifactRecord],
        query: String,
        kind: GoatArtifactKindFilter = .all
    ) -> GoatArtifactListGroups {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matching = records
            .filter { record in
                if let requiredKind = kind.artifactKind, record.kind != requiredKind {
                    return false
                }
                guard !needle.isEmpty else { return true }
                return record.title.lowercased().contains(needle)
                    || record.machineName.lowercased().contains(needle)
                    || record.kind.displayLabel.lowercased().contains(needle)
                    || record.id.lowercased().contains(needle)
            }
            .sorted { lhs, rhs in
                if lhs.updatedAt != rhs.updatedAt {
                    return lhs.updatedAt > rhs.updatedAt
                }
                let titleOrder = lhs.title.localizedCaseInsensitiveCompare(rhs.title)
                if titleOrder != .orderedSame {
                    return titleOrder == .orderedAscending
                }
                return lhs.id < rhs.id
            }

        let pinned = matching.filter(\.hasPinnedVersion)
        let recent = matching.filter { !$0.hasPinnedVersion }
        return GoatArtifactListGroups(pinned: pinned, recent: recent)
    }
}

/// Title validation synced with RN `performRename` (`1...200` chars, zero C0/C1 control characters).
public enum GoatArtifactTitleValidation {
    public static let validationErrorMessage = "Enter a title of 1 to 200 characters without control characters."

    public static func validatedTitle(from raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= GoatArtifactConstants.maxTitleLength else {
            return nil
        }
        for scalar in trimmed.unicodeScalars {
            let value = scalar.value
            if value <= 0x1F || (value >= 0x7F && value <= 0x9F) {
                return nil
            }
        }
        return trimmed
    }
}

/// Data provenance state matching RN `ArtifactSource`.
public enum GoatArtifactSourceState: Sendable, Equatable {
    case live
    case cached(savedAt: Date)
    case unavailable
}

/// Load lifecycle state for `ArtifactsBrowserView`.
public enum GoatArtifactLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case failed(String)
}

/// Optimistic-concurrency (`expectedVersion`) conflict record surfaced for explicit recovery.
public struct GoatArtifactConflict: Sendable, Equatable, Identifiable {
    public enum Operation: Sendable, Equatable {
        case rename(attemptedTitle: String)
        case delete
        case restore(targetVersion: Int)
    }

    public let id: String
    public let operation: Operation
    public let expectedVersion: Int
    public let actualVersion: Int
    public let remoteRecord: GoatArtifactRecord?
    public let message: String

    public init(
        id: String,
        operation: Operation,
        expectedVersion: Int,
        actualVersion: Int,
        remoteRecord: GoatArtifactRecord?,
        message: String
    ) {
        self.id = id
        self.operation = operation
        self.expectedVersion = expectedVersion
        self.actualVersion = actualVersion
        self.remoteRecord = remoteRecord
        self.message = message
    }
}

/// Typed domain errors thrown by `GoatArtifactsServiceProtocol`.
public enum GoatArtifactsServiceError: Error, Sendable, Equatable, LocalizedError {
    case versionConflict(expectedVersion: Int, actualVersion: Int, latestRecord: GoatArtifactRecord?)
    case notFound(artifactId: String)
    case pinLimitReached(maxPinned: Int)
    case offline(machineName: String)
    case invalidTitle(String)
    case transport(String)

    public var errorDescription: String? {
        switch self {
        case .versionConflict(let expected, let actual, _):
            return "This artifact changed remotely (expected v\(expected), latest is v\(actual)). Refresh or retry with the latest version."
        case .notFound(let artifactId):
            return "Artifact \(artifactId) could not be found."
        case .pinLimitReached(let maxPinned):
            return "This artifact already has \(maxPinned) pinned versions. Unpin one first."
        case .offline(let machineName):
            return "Connect to \(machineName) to update this artifact."
        case .invalidTitle(let reason):
            return reason
        case .transport(let reason):
            return reason
        }
    }
}

/// Quiet word-only status for inline turn artifact cards (`DESIGN.md` Bundle A5 / `PHIL-02` / `PHIL-03`).
/// Never paired with a green, blue, or gray status dot.
public enum GoatArtifactChangeStatus: String, Sendable, Equatable, Hashable, Codable {
    case created
    case updated
    case saved
    case offline

    public var quietLabel: String {
        switch self {
        case .created: return "Created"
        case .updated: return "Updated"
        case .saved: return "Saved"
        case .offline: return "Offline"
        }
    }
}

/// Lightweight inline turn artifact reference rendered by `TurnArtifactCardView` and `TurnArtifactChipView`.
/// Mirrors RN `Target` from `turnArtifactCards.logic.ts` + `TurnArtifactChip.tsx`.
public struct GoatTurnArtifactItem: Sendable, Equatable, Hashable, Identifiable {
    public let id: String
    /// Resolved artifact ID (`art_...`), or `nil` when pending lazy detail output lookup (`TurnArtifactChip.tsx:14-21`).
    public let artifactId: String?
    public let title: String
    public let kind: GoatArtifactKind
    public let version: Int?
    public let latestVersion: Int?
    public let machineName: String?
    public let changeStatus: GoatArtifactChangeStatus
    public let threadId: String?
    /// Source turn item ID when `artifactId` has not yet been resolved from kept tool detail output.
    public let pendingSourceItemId: String?

    public var isResolved: Bool {
        artifactId != nil
    }

    public init(
        id: String? = nil,
        artifactId: String?,
        title: String,
        kind: GoatArtifactKind = .code,
        version: Int? = nil,
        latestVersion: Int? = nil,
        machineName: String? = nil,
        changeStatus: GoatArtifactChangeStatus = .created,
        threadId: String? = nil,
        pendingSourceItemId: String? = nil
    ) {
        self.id = id ?? artifactId ?? "item:\(pendingSourceItemId ?? UUID().uuidString)"
        self.artifactId = artifactId
        self.title = title
        self.kind = kind
        self.version = version
        self.latestVersion = latestVersion
        self.machineName = machineName
        self.changeStatus = changeStatus
        self.threadId = threadId
        self.pendingSourceItemId = pendingSourceItemId
    }

    public init(
        record: GoatArtifactRecord,
        changeStatus: GoatArtifactChangeStatus = .created
    ) {
        self.init(
            id: "\(record.id):v\(record.version)",
            artifactId: record.id,
            title: record.title,
            kind: record.kind,
            version: record.version,
            latestVersion: record.latestVersion,
            machineName: record.machineName,
            changeStatus: changeStatus,
            threadId: record.threadId
        )
    }

    /// Concise muted metadata line (`Kind · vN · machine`, plus `vM latest` if superseded).
    public var detailSummary: String {
        guard isResolved else { return "Finding artifact…" }
        var parts: [String] = [kind.displayLabel]
        if let version {
            parts.append("v\(version)")
            if let latestVersion, latestVersion > version {
                parts.append("v\(latestVersion) latest")
            }
        }
        if let machineName, !machineName.isEmpty {
            parts.append(machineName)
        }
        return parts.joined(separator: " · ")
    }
}

/// Raw projected dynamic tool activity from a thread turn (mirrors RN `OrchestrationV2TurnItem` projection input).
public struct GoatTurnToolActivity: Sendable, Equatable, Hashable {
    public let sourceItemId: String
    public let runId: String?
    public let itemType: String
    public let status: String
    public let toolName: String?
    public let inputJSON: String?
    public let outputJSON: String?

    public init(
        sourceItemId: String,
        runId: String?,
        itemType: String = "dynamic_tool",
        status: String = "completed",
        toolName: String?,
        inputJSON: String? = nil,
        outputJSON: String? = nil
    ) {
        self.sourceItemId = sourceItemId
        self.runId = runId
        self.itemType = itemType
        self.status = status
        self.toolName = toolName
        self.inputJSON = inputJSON
        self.outputJSON = outputJSON
    }
}

/// Extracted artifact metadata from a dynamic tool output envelope (`turnArtifactCards.logic.ts:26-33`).
public struct GoatTurnArtifactOutputResult: Sendable, Equatable {
    public let artifactId: String
    public let title: String?
    public let kind: GoatArtifactKind?
    public let version: Int?

    public init(artifactId: String, title: String?, kind: GoatArtifactKind?, version: Int?) {
        self.artifactId = artifactId
        self.title = title
        self.kind = kind
        self.version = version
    }
}

/// 1:1 Swift port of RN `turnArtifactCards.logic.ts`, `TurnArtifactChip.tsx` detail recovery,
/// and `turnArtifactCards.tsx:12` remote-thread exclusion (`decodeRemoteMachineThreadId`).
public enum GoatTurnArtifactProjector {
    private static let artifactIDPattern = #"^art_[A-Za-z0-9]{1,64}$"#
    private static let directToolPattern = #"(?:^|[._:-]|__)goat_artifact_(create|update|promote)$"#

    /// Decodes a runtime remote-machine thread ID (`goat2-remote:<encoded nodeId>:<threadId>`),
    /// matching `packages/goat2-client/src/threadIdentity.ts:decodeRemoteMachineThreadId`.
    public static func decodeRemoteMachineThreadID(_ id: String) -> (nodeId: String, threadId: String)? {
        let prefix = GoatArtifactConstants.remoteMachineThreadPrefix
        guard id.hasPrefix(prefix) else { return nil }
        let rest = id.dropFirst(prefix.count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let encodedNode = String(rest[..<colon])
        let threadId = String(rest[rest.index(after: colon)...])
        guard !encodedNode.isEmpty, !threadId.isEmpty,
              let nodeId = encodedNode.removingPercentEncoding,
              !nodeId.isEmpty else {
            return nil
        }
        return (nodeId, threadId)
    }

    public static func isRemoteMachineThreadID(_ id: String?) -> Bool {
        guard let id else { return false }
        return decodeRemoteMachineThreadID(id) != nil
    }

    /// Unwraps nested JSON / `structuredContent` / `{status:"ok", value}` / `content[0].text` envelopes up to depth 4.
    public static func parseArtifactResult(from outputJSON: String?) -> GoatTurnArtifactOutputResult? {
        guard let outputJSON, !outputJSON.isEmpty else { return nil }
        guard let parsed = unwrapResultValue(outputJSON, depth: 0) as? [String: Any],
              let artifact = parsed["artifact"] as? [String: Any],
              let artifactId = validArtifactID(artifact["artifactId"]) else {
            return nil
        }
        let title = artifact["title"] as? String
        let kind = (artifact["kind"] as? String).flatMap(GoatArtifactKind.init(rawValue:))
        let versionDict = parsed["version"] as? [String: Any]
        let version = positiveInt(versionDict?["version"])
            ?? positiveInt(artifact["version"])
            ?? positiveInt(artifact["latestVersion"])
        return GoatTurnArtifactOutputResult(
            artifactId: artifactId,
            title: title,
            kind: kind,
            version: version
        )
    }

    /// Projects completed artifact tool activities grouped by `runId`, deduplicating per `artifactId`
    /// to keep the highest version while preserving non-empty titles. Returns empty for remote-machine threads.
    public static func collectByRun(
        activities: [GoatTurnToolActivity],
        threadId: String? = nil,
        machineName: String? = nil
    ) -> [String: [GoatTurnArtifactItem]] {
        if isRemoteMachineThreadID(threadId) {
            return [:]
        }
        var byRun: [String: [GoatTurnArtifactItem]] = [:]
        for activity in activities {
            guard let runId = activity.runId, !runId.isEmpty,
                  let target = projectActivity(activity, threadId: threadId, machineName: machineName) else {
                continue
            }
            var list = byRun[runId] ?? []
            if let artifactId = target.artifactId,
               let existingIndex = list.firstIndex(where: { $0.artifactId == artifactId }) {
                let existing = list[existingIndex]
                if (target.version ?? 0) >= (existing.version ?? 0) {
                    let mergedTitle = target.title == "Artifact" ? existing.title : target.title
                    let mergedKind = target.kind == .code && existing.kind != .code ? existing.kind : target.kind
                    list[existingIndex] = GoatTurnArtifactItem(
                        id: target.id,
                        artifactId: target.artifactId,
                        title: mergedTitle,
                        kind: mergedKind,
                        version: target.version,
                        latestVersion: max(target.latestVersion ?? 0, existing.latestVersion ?? 0) > 0
                            ? max(target.latestVersion ?? 0, existing.latestVersion ?? 0)
                            : nil,
                        machineName: target.machineName ?? existing.machineName,
                        changeStatus: target.changeStatus,
                        threadId: target.threadId ?? existing.threadId
                    )
                }
            } else {
                list.append(target)
            }
            byRun[runId] = list
        }
        return byRun
    }

    /// Resolves a pending (unresolved) turn artifact item once kept detail tool output is loaded (`TurnArtifactChip.tsx:14-23`).
    public static func resolvePendingItem(
        _ item: GoatTurnArtifactItem,
        from detailOutputJSON: String?
    ) -> GoatTurnArtifactItem? {
        if item.artifactId != nil {
            return item
        }
        guard let resolved = parseArtifactResult(from: detailOutputJSON) else {
            return nil
        }
        return GoatTurnArtifactItem(
            id: resolved.artifactId,
            artifactId: resolved.artifactId,
            title: item.title == "Artifact" ? (resolved.title ?? "Artifact") : item.title,
            kind: resolved.kind ?? item.kind,
            version: item.version ?? resolved.version,
            latestVersion: resolved.version ?? item.latestVersion,
            machineName: item.machineName,
            changeStatus: item.changeStatus,
            threadId: item.threadId,
            pendingSourceItemId: nil
        )
    }

    private static func projectActivity(
        _ activity: GoatTurnToolActivity,
        threadId: String?,
        machineName: String?
    ) -> GoatTurnArtifactItem? {
        guard activity.itemType == "dynamic_tool",
              activity.status == "completed",
              let toolName = activity.toolName, !toolName.isEmpty else {
            return nil
        }

        let inputDict = parseJSONObject(activity.inputJSON) ?? [:]
        let outputDict = parseJSONObject(activity.outputJSON)
        if let outputDict, (outputDict["isError"] as? Bool) == true {
            return nil
        }

        let operationKind: String?
        let args: [String: Any]
        if isGoatCallTool(toolName) {
            let target = resolveGoatCallTarget(inputDict)
            if let path = target.path {
                if ["artifact.create", "artifact.update", "artifact.promote"].contains(path) {
                    operationKind = String(path.dropFirst("artifact.".count))
                } else {
                    operationKind = matchDirectArtifactTool(path)
                }
            } else {
                operationKind = nil
            }
            args = target.args ?? [:]
        } else {
            operationKind = matchDirectArtifactTool(toolName)
            args = inputDict
        }

        guard let operationKind else { return nil }

        let found = parseArtifactResult(from: activity.outputJSON)
        let artifactId = found?.artifactId ?? (operationKind == "update" ? validArtifactID(args["artifactId"]) : nil)
        let expected = positiveInt(args["expectedVersion"])
        let version = found?.version ?? ((artifactId != nil && expected != nil) ? (expected! + 1) : nil)
        let argTitle = args["title"] as? String
        let title = found?.title ?? argTitle ?? "Artifact"
        let argKind = (args["kind"] as? String).flatMap(GoatArtifactKind.init(rawValue:))
        let kind = found?.kind ?? argKind ?? .code
        let changeStatus: GoatArtifactChangeStatus = operationKind == "update" ? .updated : (operationKind == "promote" ? .saved : .created)

        return GoatTurnArtifactItem(
            id: artifactId ?? "item:\(activity.sourceItemId)",
            artifactId: artifactId,
            title: title,
            kind: kind,
            version: version,
            latestVersion: version,
            machineName: machineName,
            changeStatus: changeStatus,
            threadId: threadId,
            pendingSourceItemId: artifactId == nil ? activity.sourceItemId : nil
        )
    }

    private static func isGoatCallTool(_ name: String) -> Bool {
        name.range(of: #"(?:^|[._:-]|__)goat_call$"#, options: .regularExpression) != nil
    }

    /// Mirrors `packages/contracts/src/agentSurface/callArguments.ts:goatCallTarget`:
    /// folds `path`/`name`/`tool`/`resource`+`verb` and `args`/`arguments`/`input`, returning empty on alias conflict.
    private static func resolveGoatCallTarget(_ input: [String: Any]) -> (path: String?, args: [String: Any]?) {
        let pathKeys = ["path", "name", "tool"]
        let argsKeys = ["args", "arguments", "input"]

        var pathCandidates: [Any] = []
        for key in pathKeys where input.keys.contains(key) {
            if let value = input[key] {
                pathCandidates.append(value)
            }
        }
        if let resource = input["resource"] as? String,
           let verb = input["verb"] as? String {
            pathCandidates.append("\(resource).\(verb)")
        }

        var resolvedPath: String?
        if let first = pathCandidates.first {
            let firstCanonical = canonicalPathTarget(first)
            guard pathCandidates.dropFirst().allSatisfy({ canonicalPathTarget($0) == firstCanonical }) else {
                return (nil, nil)
            }
            resolvedPath = first as? String
        }

        var argsCandidates: [Any] = []
        for key in argsKeys where input.keys.contains(key) {
            if let value = input[key] {
                argsCandidates.append(value)
            }
        }

        var resolvedArgs: [String: Any]?
        if let first = argsCandidates.first {
            let firstCanonical = canonicalJSON(first)
            guard argsCandidates.dropFirst().allSatisfy({ canonicalJSON($0) == firstCanonical }) else {
                return (nil, nil)
            }
            resolvedArgs = first as? [String: Any]
        }

        return (resolvedPath, resolvedArgs)
    }

    private static func canonicalPathTarget(_ value: Any) -> String {
        if let str = value as? String {
            if let direct = matchDirectArtifactTool(str) {
                return "path:artifact.\(direct)"
            }
            return "path:\(str)"
        }
        return "value:\(canonicalJSON(value))"
    }

    private static func canonicalJSON(_ value: Any) -> String {
        if let dict = value as? [String: Any] {
            let entries = dict.keys.sorted().map { key in
                "\"\(key)\":\(canonicalJSON(dict[key] ?? NSNull()))"
            }
            return "{\(entries.joined(separator: ","))}"
        }
        if let array = value as? [Any] {
            return "[\(array.map(canonicalJSON).joined(separator: ","))]"
        }
        if let str = value as? String {
            return "\"\(str)\""
        }
        if let num = value as? NSNumber {
            if CFGetTypeID(num) == CFBooleanGetTypeID() {
                return num.boolValue ? "true" : "false"
            }
            return "num:\(num.stringValue)"
        }
        return "null"
    }

    private static func matchDirectArtifactTool(_ name: String) -> String? {
        guard let regex = try? NSRegularExpression(pattern: directToolPattern) else { return nil }
        let range = NSRange(name.startIndex..., in: name)
        guard let match = regex.firstMatch(in: name, range: range),
              match.numberOfRanges >= 2,
              let kindRange = Range(match.range(at: 1), in: name) else {
            return nil
        }
        return String(name[kindRange])
    }

    private static func validArtifactID(_ value: Any?) -> String? {
        guard let str = value as? String,
              str.range(of: artifactIDPattern, options: .regularExpression) != nil else {
            return nil
        }
        return str
    }

    private static func positiveInt(_ value: Any?) -> Int? {
        if let intValue = value as? Int, intValue > 0 {
            return intValue
        }
        if let number = value as? NSNumber {
            let doubleValue = number.doubleValue
            if doubleValue > 0, doubleValue.rounded() == doubleValue, doubleValue <= Double(Int.max) {
                return Int(doubleValue)
            }
        }
        return nil
    }

    private static func parseJSONObject(_ json: String?) -> [String: Any]? {
        guard let json, let data = json.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        return object
    }

    private static func unwrapResultValue(_ value: Any, depth: Int) -> Any? {
        guard depth <= 4 else { return nil }
        if let stringValue = value as? String {
            guard let data = stringValue.data(using: .utf8),
                  let parsed = try? JSONSerialization.jsonObject(with: data) else {
                return nil
            }
            return unwrapResultValue(parsed, depth: depth + 1)
        }
        guard let dict = value as? [String: Any] else { return nil }
        if (dict["isError"] as? Bool) == true { return nil }
        if let structured = dict["structuredContent"] as? [String: Any] {
            return unwrapResultValue(structured, depth: depth + 1)
        }
        if (dict["status"] as? String) == "ok", let inner = dict["value"] {
            return unwrapResultValue(inner, depth: depth + 1)
        }
        if let content = dict["content"] as? [Any],
           let first = content.first as? [String: Any],
           let text = first["text"] {
            return unwrapResultValue(text, depth: depth + 1)
        }
        return dict
    }
}

/// Host/store service boundary for GOAT Artifacts (implemented by Pen/FFI client or preview fixture actor).
public protocol GoatArtifactsServiceProtocol: Sendable {
    func listArtifacts() async throws -> [GoatArtifactRecord]
    func fetchArtifact(id: String, version: Int?) async throws -> GoatArtifactRecord
    func renameArtifact(id: String, newTitle: String, expectedVersion: Int) async throws -> GoatArtifactRecord
    func deleteArtifact(id: String, expectedVersion: Int) async throws
    func setVersionPinned(id: String, version: Int, pinned: Bool) async throws -> GoatArtifactRecord
    func setStarred(id: String, starred: Bool) async throws -> GoatArtifactRecord
    func restoreVersion(id: String, version: Int, expectedVersion: Int) async throws -> GoatArtifactRecord
}

/// Rich in-memory fixture service covering all 6 artifact kinds, multi-version history,
/// pin limits (`ARTIFACT_MAX_PINNED_VERSIONS = 25`), bookmarking, and optimistic `expectedVersion` conflict checks.
public actor PreviewGoatArtifactsService: GoatArtifactsServiceProtocol {
    private var storage: [String: GoatArtifactRecord]

    public init(records: [GoatArtifactRecord] = PreviewGoatArtifactsService.defaultFixtures) {
        var map: [String: GoatArtifactRecord] = [:]
        for record in records {
            map[record.id] = record
        }
        self.storage = map
    }

    public static let defaultFixtures: [GoatArtifactRecord] = {
        let base = Date(timeIntervalSince1970: 1_766_100_000)
        return [
            GoatArtifactRecord(
                id: "art_q4_latency",
                title: "Q4 Pen Relay Latency Report",
                kind: .markdown,
                version: 3,
                latestVersion: 3,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 3,
                        versionId: "ver_q4_3",
                        content: """
                        # Q4 Pen Relay Latency Report

                        Native iOS cutover reduced p95 reconnect latency across cellular and LAN hops.

                        - Direct LAN p50: 4ms (0 packet drops)
                        - Tailscale Direct p95: 14ms
                        - Pen Relay fallback p95: 29ms

                        > Keep WAL quiesce checkpoints bounded under 200ms before background suspension.

                        ```swift
                        let budget = RelayTimeoutBudget(directMs: 400, relayMs: 1_800)
                        ```
                        """,
                        contentSha256: "sha256:9c41f0e3",
                        changeSummary: "Added Tailscale p95 benchmarks",
                        isPinned: true,
                        createdAt: base
                    ),
                    GoatArtifactVersion(
                        version: 2,
                        versionId: "ver_q4_2",
                        content: "# Q4 Pen Relay Latency Report\n\n- Direct LAN p50: 5ms\n- Pen Relay fallback p95: 34ms",
                        contentSha256: "sha256:7b18a201",
                        changeSummary: "Added LAN baseline",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-3_600)
                    ),
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_q4_1",
                        content: "# Q4 Pen Relay Latency Report\n\nInitial outline for Q4 relay measurements.",
                        contentSha256: "sha256:3a90e112",
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-7_200)
                    ),
                ],
                content: """
                # Q4 Pen Relay Latency Report

                Native iOS cutover reduced p95 reconnect latency across cellular and LAN hops.

                - Direct LAN p50: 4ms (0 packet drops)
                - Tailscale Direct p95: 14ms
                - Pen Relay fallback p95: 29ms

                > Keep WAL quiesce checkpoints bounded under 200ms before background suspension.

                ```swift
                let budget = RelayTimeoutBudget(directMs: 400, relayMs: 1_800)
                ```
                """,
                threadId: "thr_relay_bench",
                machineName: "mac-studio",
                updatedAt: base,
                isPinned: true,
                isPromoted: true,
                isStarred: true
            ),
            GoatArtifactRecord(
                id: "art_token_burn",
                title: "Daily Token Burn by Provider",
                kind: .chartJson,
                version: 2,
                latestVersion: 2,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 2,
                        versionId: "ver_chart_2",
                        content: """
                        {
                          "type": "bar",
                          "title": "Daily Token Burn (M)",
                          "series": [
                            { "label": "Mon", "value": 4.2 },
                            { "label": "Tue", "value": 6.8 },
                            { "label": "Wed", "value": 5.4 },
                            { "label": "Thu", "value": 7.1 }
                          ]
                        }
                        """,
                        contentSha256: "sha256:5e2219cd",
                        changeSummary: "Included Thursday usage",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-900)
                    ),
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_chart_1",
                        content: #"{"type":"bar","title":"Daily Token Burn (M)","series":[{"label":"Mon","value":4.2}]}"#,
                        contentSha256: "sha256:1b8003aa",
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-5_400)
                    ),
                ],
                content: """
                {
                  "type": "bar",
                  "title": "Daily Token Burn (M)",
                  "series": [
                    { "label": "Mon", "value": 4.2 },
                    { "label": "Tue", "value": 6.8 },
                    { "label": "Wed", "value": 5.4 },
                    { "label": "Thu", "value": 7.1 }
                  ]
                }
                """,
                threadId: "thr_usage_daily",
                machineName: "mac-studio",
                updatedAt: base.addingTimeInterval(-900),
                isPinned: false,
                isPromoted: false
            ),
            GoatArtifactRecord(
                id: "art_release_dash",
                title: "iOS Beta Release Dashboard",
                kind: .html,
                version: 1,
                latestVersion: 1,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_dash_1",
                        content: "<!doctype html><html><body><main><h1>GOAT 2 iOS Beta</h1><p>All 10 waves green.</p></main></body></html>",
                        contentSha256: "sha256:88f103da",
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-2_400)
                    ),
                ],
                content: "<!doctype html><html><body><main><h1>GOAT 2 iOS Beta</h1><p>All 10 waves green.</p></main></body></html>",
                threadId: "thr_release_beta",
                machineName: "lidge-build",
                updatedAt: base.addingTimeInterval(-2_400),
                isPinned: false,
                isPromoted: false
            ),
            GoatArtifactRecord(
                id: "art_backoff_swift",
                title: "pen_retry_backoff.swift",
                kind: .code,
                version: 2,
                latestVersion: 2,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 2,
                        versionId: "ver_code_2",
                        content: """
                        import Foundation

                        public func penRetryDelayMillis(attempt: Int, maxMillis: Int = 30_000) -> Int {
                            let clamped = max(0, min(attempt, 10))
                            return min(maxMillis, 250 * (1 << clamped))
                        }
                        """,
                        contentSha256: "sha256:20f9cc12",
                        changeSummary: "Clamped shift overflow",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-4_200)
                    ),
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_code_1",
                        content: "func penRetryDelayMillis(attempt: Int) -> Int { 250 * (1 << attempt) }",
                        contentSha256: "sha256:09cc44aa",
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-8_400)
                    ),
                ],
                content: """
                import Foundation

                public func penRetryDelayMillis(attempt: Int, maxMillis: Int = 30_000) -> Int {
                    let clamped = max(0, min(attempt, 10))
                    return min(maxMillis, 250 * (1 << clamped))
                }
                """,
                threadId: "thr_pen_retry",
                machineName: "macmini-ts",
                updatedAt: base.addingTimeInterval(-4_200),
                isPinned: false,
                isPromoted: false
            ),
            GoatArtifactRecord(
                id: "art_sync_flow",
                title: "Cutover SQLite Quiesce Sequence",
                kind: .mermaid,
                version: 1,
                latestVersion: 1,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_mmd_1",
                        content: "sequenceDiagram\n  App->>SQLite: checkpoint(TRUNCATE)\n  SQLite-->>App: ok\n  App->>iOS: suspendReady",
                        contentSha256: "sha256:41aa9021",
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-9_600)
                    ),
                ],
                content: "sequenceDiagram\n  App->>SQLite: checkpoint(TRUNCATE)\n  SQLite-->>App: ok\n  App->>iOS: suspendReady",
                threadId: "thr_cutover",
                machineName: "mac-studio",
                updatedAt: base.addingTimeInterval(-9_600),
                isPinned: false,
                isPromoted: false
            ),
            GoatArtifactRecord(
                id: "art_badge_svg",
                title: "Recessed Surface Geometry Diagram",
                kind: .svg,
                version: 1,
                latestVersion: 1,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_svg_1",
                        content: #"<svg viewBox="0 0 120 40" xmlns="http://www.w3.org/2000/svg"><rect x="2" y="2" width="116" height="36" rx="12" fill="none" stroke="currentColor"/></svg>"#,
                        contentSha256: "sha256:66bb77cc",
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: base.addingTimeInterval(-14_400)
                    ),
                ],
                content: #"<svg viewBox="0 0 120 40" xmlns="http://www.w3.org/2000/svg"><rect x="2" y="2" width="116" height="36" rx="12" fill="none" stroke="currentColor"/></svg>"#,
                threadId: "thr_design_sys",
                machineName: "mac-studio",
                updatedAt: base.addingTimeInterval(-14_400),
                isPinned: false,
                isPromoted: false
            ),
        ]
    }()

    public func listArtifacts() async throws -> [GoatArtifactRecord] {
        Array(storage.values)
    }

    public func fetchArtifact(id: String, version: Int?) async throws -> GoatArtifactRecord {
        guard let record = storage[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        if let version {
            return record.withSelectedVersion(version)
        }
        return record
    }

    /// Changes title and `updatedAt` without fabricating a new content version
    /// (matching `goat2-host-store/src/artifacts/store_delete.rs:rename`), while validating `expectedVersion`.
    public func renameArtifact(id: String, newTitle: String, expectedVersion: Int) async throws -> GoatArtifactRecord {
        guard let validTitle = GoatArtifactTitleValidation.validatedTitle(from: newTitle) else {
            throw GoatArtifactsServiceError.invalidTitle(GoatArtifactTitleValidation.validationErrorMessage)
        }
        guard var record = storage[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        guard record.latestVersion == expectedVersion else {
            throw GoatArtifactsServiceError.versionConflict(
                expectedVersion: expectedVersion,
                actualVersion: record.latestVersion,
                latestRecord: record
            )
        }
        record.title = validTitle
        record.updatedAt = Date()
        storage[id] = record
        return record
    }

    public func deleteArtifact(id: String, expectedVersion: Int) async throws {
        guard let record = storage[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        guard record.latestVersion == expectedVersion else {
            throw GoatArtifactsServiceError.versionConflict(
                expectedVersion: expectedVersion,
                actualVersion: record.latestVersion,
                latestRecord: record
            )
        }
        storage.removeValue(forKey: id)
    }

    public func setVersionPinned(id: String, version: Int, pinned: Bool) async throws -> GoatArtifactRecord {
        guard var record = storage[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        if pinned, record.pinnedVersionCount >= GoatArtifactConstants.maxPinnedVersions {
            throw GoatArtifactsServiceError.pinLimitReached(maxPinned: GoatArtifactConstants.maxPinnedVersions)
        }
        record.versionHistory = record.versionHistory.map { entry in
            guard entry.version == version else { return entry }
            return GoatArtifactVersion(
                version: entry.version,
                versionId: entry.versionId,
                content: entry.content,
                contentSha256: entry.contentSha256,
                rawBytes: entry.rawBytes,
                changeSummary: entry.changeSummary,
                isPinned: pinned,
                createdAt: entry.createdAt
            )
        }
        record.isPinned = record.versionHistory.contains(where: \.isPinned)
        storage[id] = record
        return record
    }

    public func setStarred(id: String, starred: Bool) async throws -> GoatArtifactRecord {
        guard var record = storage[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        record.isStarred = starred
        storage[id] = record
        return record
    }

    public func restoreVersion(id: String, version: Int, expectedVersion: Int) async throws -> GoatArtifactRecord {
        guard var record = storage[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        guard record.latestVersion == expectedVersion else {
            throw GoatArtifactsServiceError.versionConflict(
                expectedVersion: expectedVersion,
                actualVersion: record.latestVersion,
                latestRecord: record
            )
        }
        guard let target = record.versionHistory.first(where: { $0.version == version }) else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        let nextVersion = record.latestVersion + 1
        let now = Date()
        let entry = GoatArtifactVersion(
            version: nextVersion,
            versionId: "\(id)_v\(nextVersion)",
            content: target.content,
            contentSha256: target.contentSha256,
            changeSummary: "Restored v\(version)",
            isPinned: false,
            createdAt: now
        )
        record.latestVersion = nextVersion
        record.version = nextVersion
        record.content = target.content
        record.versionHistory.insert(entry, at: 0)
        record.updatedAt = now
        storage[id] = record
        return record
    }
}
