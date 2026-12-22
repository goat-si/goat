import SwiftUI

/// Puts the live browser thumbnail over the feed's top trailing corner (RN `ThreadDetailScreen.tsx:1563-1576`).
struct ThreadLiveBrowserFloatMount: View {
    let viewModel: ThreadDetailViewModel
    let clients: LiveSurfaceClients
    let thread: GoatThreadRef
    let isDraft: Bool
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    /// Sheets and full-screen layers already open when this thread appeared. One more means the thread is covered.
    @State private var layersAtAppear: Int?

    static func shouldMount(
        hasService: Bool, canOpen: Bool, isLoaded: Bool, isDraft: Bool, isOffline: Bool, threadID: String
    ) -> Bool {
        hasService && canOpen && isLoaded && !isDraft && !isOffline && !LiveSurfaceThreadIds.isRemoteMachineThread(threadID)
    }

    static func hasBrowserWork(_ feed: ThreadFeedSource?) -> Bool {
        feed?.entries.contains { entry in
            if case .activity(let activity) = entry { activity.action == .browser } else { false }
        } ?? false
    }

    var body: some View {
        if let navigator {
            let actions = LiveSurfaceActions(thread: thread, navigator: navigator)
            // Pinned to the thread's own machine, so a second paired host never shows the first one's browser.
            if let service = clients.scoped(to: thread.environmentId).browser,
               Self.shouldMount(
                   hasService: true, canOpen: actions.canOpenBrowserPreview, isLoaded: viewModel.isDetailLoaded,
                   isDraft: isDraft, isOffline: viewModel.isMachineOffline, threadID: thread.threadId
               ) {
                LiveBrowserFloatOverlay(
                    ref: thread, service: service, actions: actions,
                    isFocused: navigator.presentations.count <= layersAtAppear ?? navigator.presentations.count,
                    hasBrowserWork: Self.hasBrowserWork(viewModel.feedDetail?.feed)
                )
                .id("\(thread.environmentId)|\(thread.threadId)")
                .padding(.top, 8)
                .padding(.trailing, 12)
                .onAppear { if layersAtAppear == nil { layersAtAppear = navigator.presentations.count } }
            }
        }
    }
}
