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
            if !command.isEmpty { return ThreadWorkLogL10n.command(ThreadWorkLogText.compact(command), lifecycle) }
            if !title.isEmpty, !Self.genericCommandTitles.contains(title) { return Self.capitalized(title) }
            return ThreadWorkLogL10n.command(nil, lifecycle)
        case .subagent:
            return title.isEmpty ? GoatL10n.sourceText("Subagent") : title
        default:
            if !title.isEmpty { return ThreadWorkLogL10n.stepTitle(Self.capitalized(title)) }
        }
        switch kind {
        case .reasoning: return ThreadWorkLogL10n.thought(inProgress: lifecycle == .inProgress)
        case .fileChange:
            if changedFiles.count > 1 { return ThreadWorkLogL10n.summary(.edit, count: changedFiles.count) }
            return ThreadWorkLogL10n.changed(changedFiles.first.map { ($0 as NSString).lastPathComponent })
        case .fileSearch: return searchLabel ?? GoatL10n.sourceText("Searched files")
        case .webSearch: return GoatL10n.sourceText("Searched the web")
        case .approvalRequest: return GoatL10n.sourceText("Approval requested")
        case .userInputRequest: return GoatL10n.sourceText("Input requested")
        case .runInterruptResult: return GoatL10n.sourceText("Run interrupted")
        case .handoff: return GoatL10n.sourceText("Context handed off")
        case .fork: return GoatL10n.sourceText("Thread forked")
        case .threadCreated: return GoatL10n.sourceText("Thread created")
        case .proposedPlan: return GoatL10n.sourceText("Proposed plan")
        case .dynamicTool:
            switch action {
            case .read:
                return ThreadWorkLogL10n.read(changedFiles.first?.trimmingCharacters(in: .whitespaces) ?? "", more: changedFiles.count - 1)
            case .search, .codeSearch: return searchLabel ?? GoatL10n.sourceText("Tool call")
            default: return GoatL10n.sourceText("Tool call")
            }
        default: return GoatL10n.sourceText("Activity")
        }
    }

    /// RN 'formatSearchToolLabel'.
    private var searchLabel: String? {
        func clean(_ value: String?) -> String? { value?.trimmingCharacters(in: .whitespaces).nilIfBlank }
        return ThreadWorkLogL10n.searched(query: clean(searchQuery), glob: clean(searchGlob), target: clean(searchTarget))
    }

    private static func capitalized(_ phrase: String) -> String {
        guard let first = phrase.first else { return phrase }
        return first.uppercased() + phrase.dropFirst()
    }
}

private extension String {
    var nilIfBlank: String? { isEmpty ? nil : self }
}
