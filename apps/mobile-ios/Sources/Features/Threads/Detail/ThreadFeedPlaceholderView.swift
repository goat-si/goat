import SwiftUI

/// RN `ThreadFeedPlaceholder` (`apps/mobile/src/features/threads/ThreadFeedPlaceholder.tsx:13-67`): the feed area's
/// centered message, a bold title over a secondary line, at most 320 points wide, with a spinner while loading.
struct ThreadFeedPlaceholderView: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let detail: String
    var loading = false

    /// RN `ThreadFeed.tsx:965-984`: a ready thread with nothing in it and no work running.
    static let empty = (title: "No conversation yet", detail: "Ask the agent to inspect the repo, run a command, or continue the active thread.")
    /// RN `ThreadFeed.tsx:737-753`: the thread is still loading and nothing is shown yet.
    static let syncing = (title: "Syncing conversation…", detail: "Loading recent messages from the host.")

    /// The placeholder a loaded thread shows instead of the feed, or nil when the feed has something to show.
    /// RN tests the presented feed, not the messages (ThreadFeed.tsx:965-969), so work or retained entries keep it hidden.
    static func loadedContent(for detail: ThreadDetailSnapshot) -> (title: String, detail: String)? {
        guard !detail.isStreamingActive else { return nil }
        let source = ThreadFeedSourceResolver.resolve(
            feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive
        ).source
        return source.entries.isEmpty && source.activeWorkStartedAt == nil && !source.runlessWorkActive ? empty : nil
    }

    var body: some View {
        VStack(spacing: 8) {
            if loading {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel(title)
                    .padding(.bottom, 4)
            }
            Text(title)
                .font(.title3.weight(.bold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(detail)
                .font(.subheadline)
                .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: 320)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding + 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
