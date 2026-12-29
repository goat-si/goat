#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for side_chats_ffi.rs where the Rust core is not linked, which is only "swift test" on a Mac. The app never
// compiles this part. SideChatResumeTests holds it to the vectors of the core.

struct FfiSideChatCard {
    var id, machine: String
    var sideChatOf: String?
    var isArchived, hasConversation: Bool
    var createdMs: Int64?
}

struct FfiLastSideChat {
    var id: String
    var hadCard: Bool
}

func resumeSideChat(parentId: String, machine: String, cards: [FfiSideChatCard], last: FfiLastSideChat?) -> String? {
    func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    let parent = trimmed(parentId)
    guard !parent.isEmpty else { return nil }
    let own = cards.filter { $0.machine == machine && $0.sideChatOf.map(trimmed) == parent }
    if let last {
        if let card = own.first(where: { $0.id == last.id }) {
            if !card.isArchived { return card.id }
        } else if !last.hadCard {
            return last.id
        }
    }
    func rank(_ card: FfiSideChatCard) -> (Int, Int64, String) { (card.hasConversation ? 1 : 0, card.createdMs ?? .min, card.id) }
    return own.filter { !$0.isArchived }.max { rank($0) < rank($1) }?.id
}

func sideChatPageJson(parentId: String, nodeId: String?, before: String?) -> String {
    var page: [String: Any] = ["kind": "group", "groupKey": "thread:" + parentId, "filter": "all", "limit": 100, "before": before ?? NSNull()]
    if let nodeId { page["nodeId"] = nodeId }
    return LiveGoatCoreClientProjections.encodeJSON(page)
}

func isEmptySideChatPage(errorMessage: String) -> Bool {
    errorMessage.trimmingCharacters(in: .whitespacesAndNewlines) == "there is no such group"
}
#endif
