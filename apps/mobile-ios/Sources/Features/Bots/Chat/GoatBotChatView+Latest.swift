import Observation
import SwiftUI

/// Whether the way back to the newest message shows. Only the control reads it: a change must not build the chat's rows again in the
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

extension GoatBotChatView {
    /// The way back to the newest message, for a reader who is away from the end of the chat.
    func jumpToEnd() {
        // As in a thread.
        GoatHaptics.shared.trigger(.selectionTick)
        viewModel.jumpToNewest()
        goToEnd()
    }
}

/// The pill while new messages wait, else the thread's own button.
struct GoatBotLatestControl: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// New messages below. The chat reads them, not this view: they change when the reader leaves the end, and the chat has to lay out the
    /// rows above then.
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
