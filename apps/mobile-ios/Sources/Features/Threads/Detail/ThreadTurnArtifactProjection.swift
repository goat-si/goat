import Foundation

/// The artifact a completed GOAT artifact tool saved, read from the call's own input and output
/// (RN `apps/mobile/src/features/threads/turnArtifactCards.logic.ts:13-55`).
public enum ThreadTurnArtifactProjection {
    /// RN `targetOf`: a completed `goat_artifact_create|update|promote` call, or a `goat_call` to `artifact.create|update|promote`.
    /// `input` and `output` are the decoded JSON values (a JSON string is decoded first, as RN does for output).
    public static func savedArtifact(toolName: String, input: Any?, output: Any?, sourceItemID: String) -> ThreadFeedArtifactRef? {
        var kind: String?
        var args = dictionary(decoded(input)) ?? [:]
        if GoatMcpToolName.isGoatCall(toolName) {
            let call = GoatMcpToolName.goatCallTarget(decoded(input))
            if let path = call.path as? String, ["artifact.create", "artifact.update", "artifact.promote"].contains(path) {
                kind = String(path.dropFirst("artifact.".count))
            }
            args = dictionary(call.args) ?? [:]
        } else if let match = toolName.range(of: #"(?:^|[._:-]|__)goat_artifact_(create|update|promote)$"#, options: .regularExpression) {
            kind = String(toolName[match]).components(separatedBy: "goat_artifact_").last
        }
        guard let kind else { return nil }
        // Output may arrive as JSON text; a failed call counts as failed in either form (RN `item.output.isError === true`).
        if let failed = dictionary(decoded(output))?["isError"] as? Bool, failed { return nil }
        let found = artifactResult(output)
        let artifactID = found?.artifactID ?? (kind == "update" ? artifactID(args["artifactId"]) : nil)
        let expected = positiveInt(args["expectedVersion"])
        let title = found?.title ?? (args["title"] as? String) ?? ""
        let version = found?.version ?? (artifactID != nil ? expected.map { $0 + 1 } : nil)
        return ThreadFeedArtifactRef(
            id: artifactID ?? "item:\(sourceItemID)",
            artifactID: artifactID,
            title: title,
            version: version,
            pendingSourceItemID: artifactID == nil ? sourceItemID : nil
        )
    }

    /// The same, for a tool card whose arguments and output arrive as JSON text.
    public static func savedArtifact(toolName: String, inputJSON: String, outputJSON: String, sourceItemID: String) -> ThreadFeedArtifactRef? {
        savedArtifact(toolName: toolName, input: inputJSON, output: outputJSON, sourceItemID: sourceItemID)
    }

    /// RN `artifactResult` (`turnArtifactCards.logic.ts:27-33`).
    static func artifactResult(_ value: Any?) -> (artifactID: String, title: String?, version: Int?)? {
        guard let result = dictionary(resultValue(value, depth: 0)),
              let artifact = dictionary(result["artifact"]),
              let id = artifactID(artifact["artifactId"]) else { return nil }
        let version = dictionary(result["version"]).flatMap { positiveInt($0["version"]) }
            ?? positiveInt(artifact["version"]) ?? positiveInt(artifact["latestVersion"])
        return (id, artifact["title"] as? String, version)
    }

    /// RN `resultValue`: unwraps JSON text, `structuredContent`, `{status:"ok", value}` and MCP text content (`:17-26`).
    private static func resultValue(_ value: Any?, depth: Int) -> Any? {
        if depth > 4 { return nil }
        if let text = value as? String {
            guard let data = text.data(using: .utf8),
                  let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else { return nil }
            return resultValue(parsed, depth: depth + 1)
        }
        guard let record = dictionary(value), (record["isError"] as? Bool) != true else { return nil }
        if let structured = dictionary(record["structuredContent"]) { return resultValue(structured, depth: depth + 1) }
        if (record["status"] as? String) == "ok", record.keys.contains("value") { return resultValue(record["value"], depth: depth + 1) }
        if let content = record["content"] as? [Any] {
            return dictionary(content.first).map { resultValue($0["text"], depth: depth + 1) } ?? nil
        }
        return record
    }

    private static func decoded(_ value: Any?) -> Any? {
        guard let text = value as? String else { return value }
        guard let data = text.data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
    }

    private static func dictionary(_ value: Any?) -> [String: Any]? { value as? [String: Any] }

    /// RN `idOf`: `art_` followed by 1-64 letters or digits.
    private static func artifactID(_ value: Any?) -> String? {
        guard let text = value as? String, text.range(of: #"^art_[A-Za-z0-9]{1,64}$"#, options: .regularExpression) != nil else { return nil }
        return text
    }

    /// RN `numberOf`: a safe positive integer; booleans and fractions are not numbers here.
    private static func positiveInt(_ value: Any?) -> Int? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let double = number.doubleValue
        guard double > 0, double.rounded() == double, double <= 9_007_199_254_740_991 else { return nil }
        return Int(double)
    }
}

/// How RN recognizes GOAT's own MCP tools by name (`packages/shared/src/goatMcpToolPresentationBase.ts:883-946`,
/// `packages/goat2-client/src/shared/goatMcpToolLabel.ts`), limited to what the artifact chip needs: `goat_call`.
enum GoatMcpToolName {
    private static let serverAliases: Set<String> = ["goat", "goatdirect", "goat-direct", "goat_direct", "t3-code", "t3_code", "t3code"]

    /// The old pattern \s+(?:complete|completed)\s*$ retried \s+ from every space of a long run, which was quadratic. A
    /// match can only start where a run of whitespace starts, so the lookbehind skips the other starts and the possessive
    /// quantifiers never give back: the same matches (ICU's own \s and end anchor), one pass per run.
    static func withoutCompletionSuffix(_ name: String) -> String {
        name.replacingOccurrences(of: #"(?<!\s)\s++(?:complete|completed)\s*+$"#, with: "",
                                  options: [.regularExpression, .caseInsensitive])
    }

    static func isGoatCall(_ toolName: String) -> Bool {
        var label = withoutCompletionSuffix(toolName).trimmingCharacters(in: .whitespacesAndNewlines)
        if let run = captures(#"^(?:Run|Running|Ran) (mcp_\S+?)\??$"#, in: label, caseInsensitive: false)?.first { label = run }
        if label == "goat_call" { return true }
        if let parts = captures(#"^mcp__(.+?)__(.+)$"#, in: label, caseInsensitive: true), parts.count == 2 {
            return serverAliases.contains(parts[0].lowercased()) && parts[1] == "goat_call"
        }
        if let tool = captures(#"^(?:goat[-_]direct|goatdirect|goat|t3-code|t3_code|t3code)(?:[.:/]|\s*·\s*)(.+)$"#, in: label, caseInsensitive: true)?.first {
            return tool == "goat_call"
        }
        if captures(#"^(?:mcp[-_]{1,2})?(?:goat[-_]direct|goatdirect|goat|t3[-_ ]?code)(?:__|[-_.:/ ])(.+)$"#, in: label, caseInsensitive: true)?.first == "goat_call" {
            return true
        }
        // OpenCode registers `goat-<thread>_<tool>`.
        return label.range(of: #"^(?:goat|t3-code)-"#, options: [.regularExpression, .caseInsensitive]) != nil && label.hasSuffix("_goat_call")
    }

    /// RN `goatCallTarget` (`packages/contracts/src/agentSurface/callArguments.ts:60-104`): the path and args a
    /// `goat_call` input names under any of its spellings; none when two spellings disagree.
    static func goatCallTarget(_ input: Any?) -> (path: Any?, args: Any?) {
        guard let payload = input as? [String: Any] else { return (nil, nil) }
        var paths: [Any] = ["path", "name", "tool"].compactMap { payload[$0] }
        if let resource = payload["resource"] as? String, let verb = payload["verb"] as? String { paths.append("\(resource).\(verb)") }
        let args: [Any] = ["args", "arguments", "input"].compactMap { payload[$0] }
        guard agree(paths), agree(args) else { return (nil, nil) }
        return (paths.first, args.first)
    }

    /// True when every spelling given carries the same value (or none is given).
    private static func agree(_ values: [Any]) -> Bool {
        guard let first = values.first else { return true }
        let key = canonical(first)
        return values.dropFirst().allSatisfy { canonical($0) == key }
    }

    private static func canonical(_ value: Any) -> String {
        if let text = value as? String { return "s:" + text }
        guard JSONSerialization.isValidJSONObject([value]),
              let data = try? JSONSerialization.data(withJSONObject: [value], options: [.sortedKeys]) else { return "\(value)" }
        return String(decoding: data, as: UTF8.self)
    }

    /// The capture groups of the first match, or nil when the pattern does not match.
    private static func captures(_ pattern: String, in text: String, caseInsensitive: Bool) -> [String]? {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: caseInsensitive ? [.caseInsensitive] : []),
              let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        return (1..<match.numberOfRanges).compactMap { Range(match.range(at: $0), in: text).map { String(text[$0]) } }
    }
}
