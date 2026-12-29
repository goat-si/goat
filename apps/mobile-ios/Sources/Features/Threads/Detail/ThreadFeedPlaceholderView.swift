import SwiftUI

/// RN `ThreadFeedPlaceholder` (`apps/mobile/src/features/threads/ThreadFeedPlaceholder.tsx:13-67`): the feed area's
/// centered message, a bold title over a secondary line, at most 320 points wide. A thread that is loading or could not load
/// shows `ThreadOpenSkeletonView` or `ThreadOpenFailureView`.
struct ThreadFeedPlaceholderView: View {
    struct LoadedPlaceholder: Sendable, Equatable {
        let title: String
        let detail: String
    }

    @Environment(\.goatPalette) private var palette
    let title: String
    let detail: String

    /// RN `ThreadFeed.tsx:965-984`: a ready thread with nothing in it and no work running.
    static var empty: (title: String, detail: String) {
        (title: GoatL10n.sourceText("No conversation yet"), detail: GoatL10n.sourceText("Ask the agent to inspect the repo, run a command, or continue the active thread."))
    }

    /// The placeholder a loaded thread shows instead of the feed, or nil when the feed has something to show.
    /// RN tests the presented feed, not the messages (ThreadFeed.tsx:965-969), so work or retained entries keep it hidden.
    static func loadedContent(for detail: ThreadDetailSnapshot) -> LoadedPlaceholder? {
        guard !detail.isStreamingActive, !detail.hasMoreHistory else { return nil }
        let source = ThreadFeedSourceResolver.resolve(
            feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive
        ).source
        guard source.entries.isEmpty && source.activeWorkStartedAt == nil && !source.runlessWorkActive else {
            return nil
        }
        return LoadedPlaceholder(title: empty.title, detail: empty.detail)
    }

    /// Everything in the thread is work that the Tool calls setting leaves out.
    static func hiddenContent(for detail: ThreadDetailSnapshot, rows: [ThreadFeedRow]) -> LoadedPlaceholder? {
        guard !detail.hasMoreHistory, rows.isEmpty, detail.feed?.entries.isEmpty == false || !detail.messages.isEmpty else { return nil }
        return LoadedPlaceholder(title: ThreadDetailCopy.workHidden(), detail: ThreadDetailCopy.workHiddenDetail())
    }

    var body: some View {
        VStack(spacing: 10) {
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
