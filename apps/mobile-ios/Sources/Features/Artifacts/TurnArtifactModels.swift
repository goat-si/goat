import Foundation

// Turn artifact types used by the feed chip (TurnArtifactCardView.swift, lane S7). Moved unchanged out of
// ArtifactsModels.swift so the Library artifacts model can follow RN artifactsModel.ts.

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
}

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
