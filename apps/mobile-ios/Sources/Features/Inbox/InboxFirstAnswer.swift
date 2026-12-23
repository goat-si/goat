import Foundation

protocol InboxFirstAnswerReading: Sendable {
    func isAwaitingFirstInbox() -> Bool
}

extension LiveGoatCoreClient: InboxFirstAnswerReading {
    func isAwaitingFirstInbox() -> Bool { false }
}

extension LiveThreadListFacts {
    func isDismissible(inboxItemID: String) -> Bool { false }
}
