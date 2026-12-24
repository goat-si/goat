import SwiftUI

/// What the rows of a bot chat tell the screen. The rows hold this object and not closures, which are never equal: a row that did not
/// change is left alone then when others come in around it.
@MainActor
final class GoatBotFeedRowActions {
    var onDividerFrameChange: (CGRect?) -> Void = { _ in }
    var onDisclosureToggle: () -> Void = {}
    /// Show more (true) or Show less on a long reply.
    var onReplyToggle: (Bool) -> Void = { _ in }
    /// The screen holds this object, and these hold the screen.
    func disconnect() {
        onDividerFrameChange = { _ in }
        onDisclosureToggle = {}
        onReplyToggle = { _ in }
    }

    #if DEBUG
    /// Tests count which rows are built again.
    static var onBuild: ((String) -> Void)?
    #endif
}

/// One row of the live chat. It is built again only when something it shows has changed.
struct GoatBotFeedRow: View, Equatable {
    let viewModel: GoatBotFullViewModel
    let item: GoatBotChatListItem
    let width: CGFloat
    /// The clock of the chat tells nobody when it goes on.
    let moment: GoatBotFeedMoment
    let actions: GoatBotFeedRowActions
    let places: ThreadFeedRowPlaces

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.viewModel === rhs.viewModel && lhs.actions === rhs.actions && lhs.places === rhs.places
            && lhs.width == rhs.width && lhs.moment == rhs.moment && lhs.item == rhs.item
    }

    var body: some View {
        #if DEBUG
        let _ = GoatBotFeedRowActions.onBuild?(item.id)
        #endif
        GoatBotChatFeedItem(
            viewModel: viewModel, item: item, width: width,
            onDividerFrameChange: { [actions] in actions.onDividerFrameChange($0) },
            onDisclosureToggle: { [actions] in actions.onDisclosureToggle() },
            onReplyToggle: { [actions] in actions.onReplyToggle($0) }
        )
        // The keeper finds a row by its frame, so none may be empty.
        .frame(minHeight: 1)
        .modifier(ThreadFeedRowMarker(rowID: item.id, places: places))
    }
}

/// The rows near the screen, between the space of those above and the space of those below. Never a lazy stack: see `GoatBotFeedWindow`.
struct GoatBotFeedRowStack: View {
    let viewModel: GoatBotFullViewModel
    let items: [GoatBotChatListItem]
    let chatID: String
    let width: CGFloat
    let keeper: GoatBotFeedOffsetKeeper
    let places: ThreadFeedRowPlaces
    let actions: GoatBotFeedRowActions

    var body: some View {
        let layout = keeper.layout(items, chatID: chatID)
        let now = viewModel.currentDate, calendar = viewModel.clock.calendar
        VStack(alignment: .leading, spacing: 0) {
            Color.clear.frame(height: layout.above).accessibilityHidden(true)
            ForEach(items[layout.range]) { item in
                GoatBotFeedRow(
                    viewModel: viewModel, item: item, width: width, moment: GoatBotFeedMoment([item], now: now, calendar: calendar),
                    actions: actions, places: places
                )
                .equatable()
            }
            Color.clear.frame(height: layout.below).accessibilityHidden(true)
        }
    }
}
