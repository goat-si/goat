import SwiftUI

/// What the rows of a bot chat tell the screen. The rows hold this object and not closures, which are never equal: with those each row would
/// be built again whenever others come in around it.
@MainActor
final class GoatBotFeedRowActions {
    private var onDividerFrameChange: ((CGRect?) -> Void)?
    /// The divider can be laid out before the screen listens, and does not say it again.
    private var dividerFrame: CGRect?
    private(set) var onDisclosureToggle: () -> Void = {}
    /// Show more (true) or Show less on a long reply.
    private(set) var onReplyToggle: (Bool) -> Void = { _ in }

    func dividerMoved(to frame: CGRect?) {
        dividerFrame = frame
        onDividerFrameChange?(frame)
    }

    func connect(
        onDividerFrameChange: @escaping (CGRect?) -> Void, onDisclosureToggle: @escaping () -> Void, onReplyToggle: @escaping (Bool) -> Void
    ) {
        self.onDividerFrameChange = onDividerFrameChange
        self.onDisclosureToggle = onDisclosureToggle
        self.onReplyToggle = onReplyToggle
        if let dividerFrame { onDividerFrameChange(dividerFrame) }
    }

    /// The screen holds this object, and what it was given holds the screen.
    func disconnect() {
        onDividerFrameChange = nil
        onDisclosureToggle = {}
        onReplyToggle = { _ in }
    }

    #if DEBUG
    /// Tests count which rows are built again, and which words in them.
    static var onBuild: ((String) -> Void)?
    #endif

    static func noteBuild(_ part: String, of rowID: String) {
        #if DEBUG
        onBuild?(part + ":" + rowID)
        #endif
    }
}

/// All a row of the live chat shows that nobody tells it of.
///
/// The row holds this one object. As long as nothing changed it gets the same object again, and SwiftUI leaves it alone. With the values in
/// the row itself and `.equatable()` that was not certain: SwiftUI did not ask whether they are equal in the first chat an app opened, and each
/// piece of a reply built every row on screen again.
@MainActor
final class GoatBotFeedRowContent: Identifiable {
    let viewModel: GoatBotFullViewModel
    let item: GoatBotChatListItem
    let width: CGFloat
    /// The clock of the chat tells nobody when it goes on.
    let moment: GoatBotFeedMoment
    nonisolated let id: String

    init(viewModel: GoatBotFullViewModel, item: GoatBotChatListItem, width: CGFloat, moment: GoatBotFeedMoment) {
        (self.viewModel, self.item, self.width, self.moment, id) = (viewModel, item, width, moment, item.id)
    }

    func shows(_ item: GoatBotChatListItem, of viewModel: GoatBotFullViewModel, width: CGFloat, moment: GoatBotFeedMoment) -> Bool {
        self.viewModel === viewModel && self.width == width && self.moment == moment && self.item == item
    }
}

/// The contents of the rows that are laid out.
@MainActor
final class GoatBotFeedRowContents {
    private var held: [String: GoatBotFeedRowContent] = [:]

    func rows(
        _ items: ArraySlice<GoatBotChatListItem>, of viewModel: GoatBotFullViewModel, width: CGFloat, moment: GoatBotFeedMoment
    ) -> [GoatBotFeedRowContent] {
        let rows = items.map { item in
            let part = moment.part(for: item)
            if let row = held[item.id], row.shows(item, of: viewModel, width: width, moment: part) { return row }
            return GoatBotFeedRowContent(viewModel: viewModel, item: item, width: width, moment: part)
        }
        held = Dictionary(rows.map { ($0.id, $0) }) { first, _ in first }
        return rows
    }
}

struct GoatBotFeedRow: View {
    let content: GoatBotFeedRowContent
    let actions: GoatBotFeedRowActions
    let places: ThreadFeedRowPlaces

    var body: some View {
        let _ = GoatBotFeedRowActions.noteBuild("row", of: content.id)
        GoatBotChatFeedItem(
            viewModel: content.viewModel, item: content.item, width: content.width,
            onDividerFrameChange: { [actions] in actions.dividerMoved(to: $0) },
            onDisclosureToggle: { [actions] in actions.onDisclosureToggle() },
            onReplyToggle: { [actions] in actions.onReplyToggle($0) }
        )
        // The keeper finds a row by its frame, so none may be empty.
        .frame(minHeight: 1)
        .modifier(ThreadFeedRowMarker(rowID: content.id, places: places))
    }
}

/// The rows near the screen, between the space of those above and the space of those below. Never a lazy stack: see `GoatBotFeedWindow`.
struct GoatBotFeedRowStack: View {
    let viewModel: GoatBotFullViewModel
    let items: [GoatBotChatListItem]
    let chatID: String
    let width: CGFloat
    /// From the screen, which is built again when the person returns to it. Nobody tells this stack that a day began.
    let moment: GoatBotFeedMoment
    let tracker: GoatBotFeedScrollTracker

    var body: some View {
        let layout = tracker.placeKeeper.layout(items, chatID: chatID)
        VStack(alignment: .leading, spacing: 0) {
            Color.clear.frame(height: layout.above).accessibilityHidden(true)
            ForEach(tracker.rowContents.rows(items[layout.range], of: viewModel, width: width, moment: moment)) { content in
                GoatBotFeedRow(content: content, actions: tracker.rowActions, places: tracker.places)
            }
            Color.clear.frame(height: layout.below).accessibilityHidden(true)
        }
    }
}
