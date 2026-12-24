import Observation
import SwiftUI

/// Whether the way back to the newest message shows. Only the control reads it: a change must not build the chat's lazy rows again in the
/// middle of their layout.
@MainActor
@Observable
final class GoatBotLatestState {
    /// The thread's rule (`ThreadDetailViewModel.updateFeedEnd`): away from the end and not following it.
    private(set) var isAway = false
    /// The chat stands at its end or close to it, or is too short to scroll.
    @ObservationIgnored var isNearEnd = true { didSet { update() } }
    @ObservationIgnored var isFollowing = true { didSet { update() } }

    private func update() {
        let next = !isFollowing && !isNearEnd
        if next != isAway { isAway = next }
    }
}

/// The way back to the newest message, for a reader who is away from the end of the chat.
extension GoatBotChatView {
    /// The position can be reported before the finger is, and not again. A chat the reader took away from its end then went on following.
    func noteReaderLeftEnd() {
        guard scrollTracker.anchor.userScrolling, !scrollTracker.latest.isNearEnd, scrollTracker.anchor.isFollowingBottom else { return }
        scrollTracker.anchor.isFollowingBottom = false
        if isFollowingBottom { isFollowingBottom = false }
        viewModel.handleFeedScrollPosition(atEnd: false)
    }

    /// Goes to the newest message and follows it again, whatever moved the chat until now.
    func jumpToEnd(proxy: ScrollViewProxy) {
        // As in a thread.
        GoatHaptics.shared.trigger(.selectionTick)
        scrollTracker.cancelPendingScroll()
        scrollTracker.cancelDisclosureSettle()
        scrollTracker.placeKeeper.stopFling()
        scrollTracker.anchor.userScrolling = false
        scrollTracker.anchor.followEnd()
        if !isFollowingBottom { isFollowingBottom = true }
        viewModel.handleFeedScrollPosition(atEnd: true)
        viewModel.jumpToNewest()
        // An earlier follow may be waiting for a chat at rest.
        scrollTracker.stabilizingChatID = nil
        anchorToBottom(proxy: proxy)
    }
}

/// The pill while new messages wait, else the thread's own button.
struct GoatBotLatestControl: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// New messages below. The chat reads them, not this view: they change when the reader leaves the end, and the chat has to lay out the
    /// rows above then. Without that, reading the screen for VoiceOver could send SwiftUI's lazy stack into a layout without an end.
    let newBelow: Int
    let latest: GoatBotLatestState
    let onPress: () -> Void

    var body: some View {
        let state = FloatingControlState(showsScrollToEnd: latest.isAway && newBelow == 0)
        ZStack(alignment: .bottom) {
            if newBelow > 0 {
                GoatBotNewBelowPillView(count: newBelow, onPress: onPress)
            } else {
                SubagentFloatingCapsuleView(state: state, actions: FloatingControlActions(
                    openDevicePreview: {}, openBrowserPreview: {}, openAgents: {}, openQueue: {}, stop: {}, scrollToEnd: onPress
                ))
                .padding(.bottom, ThreadFloatingControlLogic.bottomGap)
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.24), value: state)
    }
}
