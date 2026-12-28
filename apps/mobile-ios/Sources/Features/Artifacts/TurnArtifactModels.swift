import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Shared GOAT artifact constants synced with `@goat2/client` and `goat2-contracts`.
public enum GoatArtifactConstants {
    public static let maxPinnedVersions: Int = 25
    public static let maxTitleLength: Int = 200
    public static let remoteMachineThreadPrefix: String = "goat2-remote:"
}

public enum GoatArtifactKind: String, Sendable, Equatable, Hashable, CaseIterable, Codable, Identifiable {
    case html = "html", markdown = "markdown", svg = "svg", mermaid = "mermaid", chartJson = "chart_json", code = "code"
    public var id: String { rawValue }
    public var displayLabel: String {
        switch self {
        case .html: "HTML"
        case .markdown: "Markdown"
        case .svg: "SVG"
        case .mermaid: "Mermaid"
        case .chartJson: GoatL10n.sourceText("Chart")
        case .code: GoatL10n.sourceText("Code")
        }
    }
    public var sfSymbol: String {
        switch self {
        case .html: "globe"
        case .markdown: "doc.text"
        case .svg: "square.on.circle"
        case .mermaid: "point.3.connected.trianglepath.dotted"
        case .chartJson: "chart.bar"
        case .code: "chevron.left.forwardslash.chevron.right"
        }
    }
    public var fileExtension: String {
        switch self {
        case .html: "html"
        case .markdown: "md"
        case .svg: "svg"
        case .mermaid: "mmd"
        case .chartJson: "json"
        case .code: "txt"
        }
    }
}

public enum GoatArtifactChangeStatus: String, Sendable, Equatable, Hashable, Codable {
    case created, updated, saved, offline
    public var quietLabel: String {
        switch self {
        case .created: GoatL10n.sourceText("Created")
        case .updated: GoatL10n.sourceText("Updated")
        case .saved: GoatL10n.sourceText("Saved")
        case .offline: GoatL10n.sourceText("Offline")
        }
    }
}

public struct GoatTurnArtifactItem: Sendable, Equatable, Hashable, Identifiable {
    public let id: String
    public let artifactId: String?
    public let title: String
    public let kind: GoatArtifactKind
    public let version: Int?
    public let latestVersion: Int?
    public let machineName: String?
    public let changeStatus: GoatArtifactChangeStatus
    public let threadId: String?
    public let pendingSourceItemId: String?
    public var isResolved: Bool { artifactId != nil }

    public init(
        id: String? = nil, artifactId: String?, title: String, kind: GoatArtifactKind = .code,
        version: Int? = nil, latestVersion: Int? = nil, machineName: String? = nil,
        changeStatus: GoatArtifactChangeStatus = .created, threadId: String? = nil, pendingSourceItemId: String? = nil
    ) {
        self.id = id ?? artifactId ?? "item:\(pendingSourceItemId ?? UUID().uuidString)"
        self.artifactId = artifactId; self.title = title; self.kind = kind
        self.version = version; self.latestVersion = latestVersion; self.machineName = machineName
        self.changeStatus = changeStatus; self.threadId = threadId; self.pendingSourceItemId = pendingSourceItemId
    }

    public var detailSummary: String {
        guard isResolved else { return GoatL10n.sourceText("Finding artifact…") }
        var parts = [kind.displayLabel]
        if let version {
            parts.append("v\(version)")
            if let latestVersion, latestVersion > version { parts.append(GoatL10n.sourceText("v\(latestVersion) latest")) }
        }
        if let machineName, !machineName.isEmpty { parts.append(machineName) }
        return parts.joined(separator: " · ")
    }
}

public struct GoatTurnToolActivity: Sendable, Equatable, Hashable {
    public let sourceItemId: String
    public let runId: String?
    public let itemType: String
    public let status: String
    public let toolName: String?
    public let inputJSON: String?
    public let outputJSON: String?

    public init(
        sourceItemId: String, runId: String?, itemType: String = "dynamic_tool",
        status: String = "completed", toolName: String?, inputJSON: String? = nil, outputJSON: String? = nil
    ) {
        self.sourceItemId = sourceItemId; self.runId = runId; self.itemType = itemType
        self.status = status; self.toolName = toolName; self.inputJSON = inputJSON; self.outputJSON = outputJSON
    }
}

public struct GoatTurnArtifactOutputResult: Sendable, Equatable {
    public let artifactId: String
    public let title: String?
    public let kind: GoatArtifactKind?
    public let version: Int?
    public init(artifactId: String, title: String?, kind: GoatArtifactKind?, version: Int?) {
        self.artifactId = artifactId; self.title = title; self.kind = kind; self.version = version
    }
}

/// Turn-artifact projector routing remote-machine ID decoding through `wire_parse_host_scoped_id_json`
/// and tool-activity extraction through Rust `ArtifactStoreHandle.project_turn_artifact_envelope` (`MIG-18`).
public enum GoatTurnArtifactProjector {
    private static let artifactIDPattern = #"^art_[A-Za-z0-9]{1,64}$"#
    private static let directToolPattern = #"(?:^|[._:-]|__)goat_artifact_(create|update|promote)$"#

    public static func decodeRemoteMachineThreadID(_ id: String) -> (nodeId: String, threadId: String)? {
        #if canImport(GoatClientCore)
        let raw = GoatClientCore.wireParseHostScopedIdJson(raw: id)
        if let data = raw.data(using: .utf8),
           let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           (root["ok"] as? Bool) == true,
           let env = root["data"] as? [String: Any],
           let remote = env["remoteMachine"] as? [String: Any],
           let nodeId = remote["nodeId"] as? String,
           let threadId = remote["threadId"] as? String {
            return (nodeId, threadId)
        }
        return nil
        #else
        let prefix = GoatArtifactConstants.remoteMachineThreadPrefix
        guard id.hasPrefix(prefix) else { return nil }
        let rest = id.dropFirst(prefix.count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let encodedNode = String(rest[..<colon])
        let threadId = String(rest[rest.index(after: colon)...])
        guard !encodedNode.isEmpty, !threadId.isEmpty,
              let nodeId = encodedNode.removingPercentEncoding, !nodeId.isEmpty else { return nil }
        return (nodeId, threadId)
        #endif
    }

    public static func isRemoteMachineThreadID(_ id: String?) -> Bool {
        id.flatMap(decodeRemoteMachineThreadID) != nil
    }

    public static func parseArtifactResult(from outputJSON: String?) -> GoatTurnArtifactOutputResult? {
        guard let outputJSON, !outputJSON.isEmpty,
              let parsed = unwrapResultValue(outputJSON, depth: 0) as? [String: Any],
              let artifact = parsed["artifact"] as? [String: Any],
              let artifactId = validArtifactID(artifact["artifactId"]) else { return nil }
        let versionDict = parsed["version"] as? [String: Any]
        return GoatTurnArtifactOutputResult(
            artifactId: artifactId,
            title: artifact["title"] as? String,
            kind: (artifact["kind"] as? String).flatMap(GoatArtifactKind.init(rawValue:)),
            version: positiveInt(versionDict?["version"]) ?? positiveInt(artifact["version"]) ?? positiveInt(artifact["latestVersion"])
        )
    }

    public static func collectByRun(
        activities: [GoatTurnToolActivity], threadId: String? = nil, machineName: String? = nil
    ) -> [String: [GoatTurnArtifactItem]] {
        if isRemoteMachineThreadID(threadId) { return [:] }
        var byRun: [String: [GoatTurnArtifactItem]] = [:]
        for activity in activities {
            guard let runId = activity.runId, !runId.isEmpty,
                  let target = projectActivity(activity, threadId: threadId, machineName: machineName) else { continue }
            var list = byRun[runId] ?? []
            if let artifactId = target.artifactId, let idx = list.firstIndex(where: { $0.artifactId == artifactId }) {
                let existing = list[idx]
                if (target.version ?? 0) >= (existing.version ?? 0) {
                    let maxVer = max(target.latestVersion ?? 0, existing.latestVersion ?? 0)
                    list[idx] = GoatTurnArtifactItem(
                        id: target.id, artifactId: target.artifactId,
                        title: target.title == "Artifact" ? existing.title : target.title,
                        kind: (target.kind == .code && existing.kind != .code) ? existing.kind : target.kind,
                        version: target.version, latestVersion: maxVer > 0 ? maxVer : nil,
                        machineName: target.machineName ?? existing.machineName,
                        changeStatus: target.changeStatus, threadId: target.threadId ?? existing.threadId
                    )
                }
            } else {
                list.append(target)
            }
            byRun[runId] = list
        }
        return byRun
    }

    public static func resolvePendingItem(_ item: GoatTurnArtifactItem, from detailOutputJSON: String?) -> GoatTurnArtifactItem? {
        if item.artifactId != nil { return item }
        guard let resolved = parseArtifactResult(from: detailOutputJSON) else { return nil }
        return GoatTurnArtifactItem(
            id: resolved.artifactId, artifactId: resolved.artifactId,
            title: item.title == "Artifact" ? (resolved.title ?? "Artifact") : item.title,
            kind: resolved.kind ?? item.kind, version: item.version ?? resolved.version,
            latestVersion: resolved.version ?? item.latestVersion, machineName: item.machineName,
            changeStatus: item.changeStatus, threadId: item.threadId, pendingSourceItemId: nil
        )
    }

    private static func projectActivity(_ activity: GoatTurnToolActivity, threadId: String?, machineName: String?) -> GoatTurnArtifactItem? {
        guard activity.itemType == "dynamic_tool", activity.status == "completed",
              let toolName = activity.toolName, !toolName.isEmpty else { return nil }
        let inputDict = parseJSONObject(activity.inputJSON) ?? [:]
        if (parseJSONObject(activity.outputJSON)?["isError"] as? Bool) == true { return nil }

        let (opKind, args) = resolveOperation(toolName: toolName, inputDict: inputDict)
        guard let opKind else { return nil }
        let changeStatus: GoatArtifactChangeStatus = opKind == "update" ? .updated : (opKind == "promote" ? .saved : .created)

        if let rustJSON = GoatArtifactRustStore.shared.projectTurnArtifactJSON(
            toolName: toolName, inputJSON: activity.inputJSON ?? "{}",
            outputJSON: activity.outputJSON ?? "{}", sourceItemID: activity.sourceItemId
        ), let obj = parseJSONObject(rustJSON) {
            let aid = obj["artifactId"] as? String
            let found = parseArtifactResult(from: activity.outputJSON)
            let kind = found?.kind ?? (args["kind"] as? String).flatMap(GoatArtifactKind.init(rawValue:)) ?? .code
            let version = positiveInt(obj["version"]) ?? found?.version
            return GoatTurnArtifactItem(
                id: (obj["id"] as? String) ?? aid ?? "item:\(activity.sourceItemId)",
                artifactId: aid, title: (obj["title"] as? String) ?? "Artifact", kind: kind,
                version: version, latestVersion: version, machineName: machineName,
                changeStatus: changeStatus, threadId: threadId, pendingSourceItemId: obj["pendingSourceItemId"] as? String
            )
        }

        let found = parseArtifactResult(from: activity.outputJSON)
        let artifactId = found?.artifactId ?? (opKind == "update" ? validArtifactID(args["artifactId"]) : nil)
        let expected = positiveInt(args["expectedVersion"])
        let version = found?.version ?? ((artifactId != nil && expected != nil) ? (expected! + 1) : nil)
        return GoatTurnArtifactItem(
            id: artifactId ?? "item:\(activity.sourceItemId)", artifactId: artifactId,
            title: found?.title ?? (args["title"] as? String) ?? "Artifact",
            kind: found?.kind ?? (args["kind"] as? String).flatMap(GoatArtifactKind.init(rawValue:)) ?? .code,
            version: version, latestVersion: version, machineName: machineName, changeStatus: changeStatus,
            threadId: threadId, pendingSourceItemId: artifactId == nil ? activity.sourceItemId : nil
        )
    }

    private static func resolveOperation(toolName: String, inputDict: [String: Any]) -> (String?, [String: Any]) {
        guard toolName.range(of: #"(?:^|[._:-]|__)goat_call$"#, options: .regularExpression) != nil else {
            return (matchDirectArtifactTool(toolName), inputDict)
        }
        var pathCandidates: [Any] = ["path", "name", "tool"].compactMap { inputDict[$0] }
        if let r = inputDict["resource"] as? String, let v = inputDict["verb"] as? String { pathCandidates.append("\(r).\(v)") }
        var resolvedPath: String?
        if let first = pathCandidates.first {
            let c0 = canonicalPathTarget(first)
            guard pathCandidates.dropFirst().allSatisfy({ canonicalPathTarget($0) == c0 }) else { return (nil, [:]) }
            resolvedPath = first as? String
        }
        let argsCandidates: [Any] = ["args", "arguments", "input"].compactMap { inputDict[$0] }
        var resolvedArgs: [String: Any] = [:]
        if let first = argsCandidates.first {
            let c0 = canonicalJSON(first)
            guard argsCandidates.dropFirst().allSatisfy({ canonicalJSON($0) == c0 }) else { return (nil, [:]) }
            resolvedArgs = (first as? [String: Any]) ?? [:]
        }
        guard let path = resolvedPath else { return (nil, resolvedArgs) }
        if ["artifact.create", "artifact.update", "artifact.promote"].contains(path) {
            return (String(path.dropFirst("artifact.".count)), resolvedArgs)
        }
        return (matchDirectArtifactTool(path), resolvedArgs)
    }

    private static func canonicalPathTarget(_ value: Any) -> String {
        if let s = value as? String {
            return matchDirectArtifactTool(s).map { "path:artifact.\($0)" } ?? "path:\(s)"
        }
        return "value:\(canonicalJSON(value))"
    }

    private static func canonicalJSON(_ value: Any) -> String {
        if let d = value as? [String: Any] {
            return "{\(d.keys.sorted().map { "\"\($0)\":\(canonicalJSON(d[$0] ?? NSNull()))" }.joined(separator: ","))}"
        }
        if let a = value as? [Any] { return "[\(a.map(canonicalJSON).joined(separator: ","))]" }
        if let s = value as? String { return "\"\(s)\"" }
        if let n = value as? NSNumber {
            return CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : "num:\(n.stringValue)"
        }
        return "null"
    }

    private static func matchDirectArtifactTool(_ name: String) -> String? {
        guard let regex = try? NSRegularExpression(pattern: directToolPattern),
              let m = regex.firstMatch(in: name, range: NSRange(name.startIndex..., in: name)),
              m.numberOfRanges >= 2, let r = Range(m.range(at: 1), in: name) else { return nil }
        return String(name[r])
    }

    private static func validArtifactID(_ value: Any?) -> String? {
        guard let s = value as? String, s.range(of: artifactIDPattern, options: .regularExpression) != nil else { return nil }
        return s
    }

    /// Up to 2^53 - 1 as in `ThreadTurnArtifactProjection`, so the next version still fits.
    private static func positiveInt(_ value: Any?) -> Int? {
        guard let d = (value as? NSNumber)?.doubleValue, d > 0, d.rounded() == d, d <= 9_007_199_254_740_991 else { return nil }
        return Int(d)
    }

    private static func parseJSONObject(_ json: String?) -> [String: Any]? {
        guard let data = json?.data(using: .utf8) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }

    private static func unwrapResultValue(_ value: Any, depth: Int) -> Any? {
        guard depth <= 4 else { return nil }
        if let s = value as? String, let data = s.data(using: .utf8),
           let parsed = try? JSONSerialization.jsonObject(with: data) {
            return unwrapResultValue(parsed, depth: depth + 1)
        }
        guard let d = value as? [String: Any], (d["isError"] as? Bool) != true else { return nil }
        if let sc = d["structuredContent"] as? [String: Any] { return unwrapResultValue(sc, depth: depth + 1) }
        if (d["status"] as? String) == "ok", let inner = d["value"] { return unwrapResultValue(inner, depth: depth + 1) }
        if let first = (d["content"] as? [Any])?.first as? [String: Any], let text = first["text"] {
            return unwrapResultValue(text, depth: depth + 1)
        }
        return d
    }
}
