import Foundation

/// The row label of a work item, worded on the phone from the item's structured fields (RN `itemSummary`,
/// `lib/threadActivity.ts:380-450`; command verbs `goat2-client/src/work-log/presentation.ts:44-91`; read and search labels
/// `shared/toolActivity.ts:683-715`). The item's own title, when the host sends one, comes first, as in RN.
extension ThreadFeedActivity {
    private static let genericCommandTitles: Set<String> = ["Ran command", "Run command", "Command"]

    var displayLabel: String {
        let title = label.trimmingCharacters(in: .whitespacesAndNewlines)
        switch kind {
        case .commandExecution:
            let command = callText?.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init)?
                .trimmingCharacters(in: .whitespaces) ?? ""
            if !command.isEmpty { return "\(commandVerb) \(ThreadWorkLogText.compact(command))" }
            if !title.isEmpty, !Self.genericCommandTitles.contains(title) { return Self.capitalized(title) }
            return "\(commandVerb) command"
        case .subagent:
            return title.isEmpty ? "Subagent" : title
        default:
            if !title.isEmpty { return Self.capitalized(title) }
        }
        switch kind {
        case .reasoning: return lifecycle == .inProgress ? "Thinking" : "Thought"
        case .fileChange:
            if changedFiles.count > 1 { return "Changed \(changedFiles.count) files" }
            return "Changed \(changedFiles.first.map { ($0 as NSString).lastPathComponent } ?? "file")"
        case .fileSearch: return searchLabel ?? "Searched files"
        case .webSearch: return "Searched the web"
        case .approvalRequest: return "Approval requested"
        case .userInputRequest: return "Input requested"
        case .runInterruptResult: return "Run interrupted"
        case .handoff: return "Context handed off"
        case .fork: return "Thread forked"
        case .threadCreated: return "Thread created"
        case .proposedPlan: return "Proposed plan"
        case .dynamicTool:
            switch action {
            case .read:
                let path = changedFiles.first?.trimmingCharacters(in: .whitespaces) ?? ""
                let suffix = changedFiles.count > 1 ? " +\(changedFiles.count - 1) more" : ""
                return path.isEmpty ? "Read file\(suffix)" : "Read \(path)\(suffix)"
            case .search, .codeSearch: return searchLabel ?? "Tool call"
            default: return "Tool call"
            }
        default: return "Activity"
        }
    }

    /// RN `commandVerb`: "Running", "Failed", "Declined", "Stopped", otherwise "Ran".
    private var commandVerb: String {
        switch lifecycle {
        case .inProgress: "Running"
        case .failed: "Failed"
        case .declined: "Declined"
        case .stopped: "Stopped"
        default: "Ran"
        }
    }

    /// RN `formatSearchToolLabel`.
    private var searchLabel: String? {
        func clean(_ value: String?) -> String? { value?.trimmingCharacters(in: .whitespaces).nilIfBlank }
        let query = clean(searchQuery), glob = clean(searchGlob), target = clean(searchTarget)
        if let query, let target { return "Searched \(query) in \(target)" }
        if let glob, let target { return "Searched files \(glob) in \(target)" }
        if let glob { return "Searched files \(glob)" }
        if let query { return "Searched \(query)" }
        if let target { return "Searched in \(target)" }
        return nil
    }

    private static func capitalized(_ phrase: String) -> String {
        guard let first = phrase.first else { return phrase }
        return first.uppercased() + phrase.dropFirst()
    }
}

private extension String {
    var nilIfBlank: String? { isEmpty ? nil : self }
}
