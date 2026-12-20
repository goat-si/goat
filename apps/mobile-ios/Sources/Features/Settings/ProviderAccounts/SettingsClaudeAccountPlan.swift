import Foundation

/// Claude account creation (claude-account-plan.ts:13-38 and providerInstanceIds.ts:1-28, origin/goat2).
enum SettingsClaudeAccountPlan {
    enum Failure: Equatable {
        case nameRequired
        case directoryRequired
    }
    enum Result: Equatable {
        case failure(Failure)
        case success(instanceID: String, name: String, directory: String)
    }
    static func create(name: String, directory: String, existingIDs: Set<String>) -> Result {
        let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let path = directory.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !label.isEmpty else { return .failure(.nameRequired) }
        guard !path.isEmpty else { return .failure(.directoryRequired) }
        let lowered = label.lowercased()
        let slug = lowered.replacingOccurrences(of: "[^a-z0-9]+", with: "_", options: .regularExpression)
            .trimmingCharacters(in: CharacterSet(charactersIn: "_"))
        let limited = String(slug.prefix(48))
        let base = limited.isEmpty ? "claudeAgent" : "claudeAgent_\(limited)"
        let occupied = existingIDs.union(["claudeAgent"])
        var id = base
        var suffix = 2
        while occupied.contains(id) {
            let tail = "_\(suffix)"
            id = String(base.prefix(64 - tail.count)) + tail
            suffix += 1
        }
        return .success(instanceID: id, name: label, directory: path)
    }
    static func canRemove(instanceID: String) -> Bool { instanceID != "claudeAgent" }
}
