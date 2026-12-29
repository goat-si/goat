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
    var state: FfiSideChatState
    var updatedMs: Int64?
}

enum FfiSideChatState: Sendable { case idle, newAnswer, failed, working, needsYou }

struct FfiShownSideChats {
    var ids: [String]
    var state: FfiSideChatState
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

func shownSideChats(parentId: String, machine: String, cards: [FfiSideChatCard], lastId: String?) -> FfiShownSideChats? {
    let parent = parentId.trimmingCharacters(in: .whitespacesAndNewlines)
    func rank(_ card: FfiSideChatCard) -> (Int64, Int64, String) {
        let created = card.createdMs ?? .min
        return (max(card.updatedMs ?? .min, created), created, card.id)
    }
    func isUsed(_ card: FfiSideChatCard) -> Bool { card.hasConversation || card.state != .idle || card.id == lastId }
    func urgency(_ state: FfiSideChatState) -> Int {
        switch state { case .idle: 0 case .newAnswer: 1 case .failed: 2 case .working: 3 case .needsYou: 4 }
    }
    let open = cards.filter {
        !parent.isEmpty && !$0.isArchived && $0.machine == machine && $0.sideChatOf?.trimmingCharacters(in: .whitespacesAndNewlines) == parent
    }.sorted { rank($0) > rank($1) }
    let shown = open.contains(where: isUsed) ? open.filter(isUsed) : Array(open.prefix(1))
    guard let state = shown.map(\.state).max(by: { urgency($0) < urgency($1) }) else { return nil }
    return FfiShownSideChats(ids: shown.map(\.id), state: state)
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
