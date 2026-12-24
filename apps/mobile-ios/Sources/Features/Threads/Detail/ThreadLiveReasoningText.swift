import SwiftUI

/// Text of a reasoning item, which grows while the agent thinks. Only this view follows the stream, so a long thought does not
/// lay out the feed again with every word.
struct ThreadLiveReasoningText<Content: View>: View {
    @Environment(\.goatActiveThreadRef) private var threadRef
    /// Nil once the item is finished: `text` is all of it then.
    let liveItemID: String?
    let text: String
    @ViewBuilder let content: (String) -> Content
    @State private var streamed: String?

    /// Markdown is parsed again for every change, so words that arrive together show together.
    private static var pace: Duration { .milliseconds(120) }

    private struct StreamKey: Hashable {
        let thread: GoatThreadRef?
        let itemID: String?
    }

    var body: some View {
        content(liveItemID == nil ? text : streamed ?? text)
            .task(id: StreamKey(thread: threadRef, itemID: liveItemID)) {
                streamed = nil
                guard let liveItemID, let threadRef else { return }
                for await next in LiveToolOutputRouter.shared.updates(
                    environmentID: threadRef.environmentId, threadID: threadRef.threadId, itemID: liveItemID
                ) {
                    streamed = next
                    guard (try? await Task.sleep(for: Self.pace)) != nil else { return }
                }
            }
    }
}

extension ThreadFeedActivity {
    /// The item to follow while its reasoning is still written.
    var liveReasoningItemID: String? { kind == .reasoning && lifecycle == .inProgress ? id : nil }
}
