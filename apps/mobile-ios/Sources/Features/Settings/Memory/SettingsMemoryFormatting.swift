import Foundation

/// RN Goat2Memory.ts:35-56.
public enum SettingsMemoryFormatting {
    public static func group(path: String, kind: String, hasConflict: Bool) -> String {
        if hasConflict || kind == "conflict" { return "conflicts" }
        if path.hasPrefix("bots/") { return "bots" }
        switch kind {
        case "l1": return "core"
        case "project", "work": return "projects"
        case "machine": return "machines"
        case "company", "people", "entity": return "people"
        case "concept": return "concepts"
        case "site": return "sites"
        case "agent", "playbook": return "agent"
        case "task": return "tasks"
        case "external": return "external"
        case "bot": return "bots"
        case "episodic": return "episodic"
        case "thread": return "threads"
        default: return "other"
        }
    }

    public static func contentLines(_ content: String) -> [String] {
        content.split(separator: "\n", omittingEmptySubsequences: false).compactMap { line in
            var result = String(line)
            while result.last?.isWhitespace == true { result.removeLast() }
            return result.isEmpty ? nil : result
        }
    }
}
