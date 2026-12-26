import SwiftUI

/// How tall Bot Chat's cards above the composer may grow together: approvals, the approvals of threads this chat started,
/// questions, the person's requests and proposals. Each used to cap itself (240 to 320 pt) and four at once took more
/// than a phone with the keyboard up has, so the feed shrank to nothing. Now they share one scroll that takes at most
/// this share of the chat's column, and the feed always keeps the rest.
enum GoatBotDockBudget {
    /// The cards' share of the column, header and composer included.
    static let columnShare: CGFloat = 0.45
    /// Never less than this, so one card's head and its first answer stay in view.
    static let minimum: CGFloat = 120

    /// The scroll's height: the cards' own height, at most the budget. Before either is measured, RN's 240 pt.
    static func maxHeight(columnHeight: CGFloat, contentHeight: CGFloat) -> CGFloat {
        let cap = columnHeight > 0 ? max(minimum, (columnHeight * columnShare).rounded(.down)) : GoatBotFullMetrics.approvalsMaxHeight
        return contentHeight > 0 ? min(contentHeight, cap) : cap
    }
}

/// Scrolls the shared dock to a card's control, such as the text field a question card just focused.
struct GoatBotDockReveal {
    let reveal: @MainActor (String?) -> Void
    @MainActor func callAsFunction(_ id: String?) { reveal(id) }
}

extension EnvironmentValues {
    @Entry var goatBotDockReveal: GoatBotDockReveal?
}

/// The one scroll Bot Chat's cards above the composer share (`GoatBotDockBudget`). A card asks it, through
/// `goatBotDockReveal`, to keep a focused field in view; it asks again when the keyboard shrinks the column.
struct GoatBotSharedDock<Content: View>: View {
    let columnHeight: CGFloat
    @ViewBuilder let content: () -> Content
    @State private var contentHeight: CGFloat = 0
    @State private var revealID: String?

    var body: some View {
        let limit = GoatBotDockBudget.maxHeight(columnHeight: columnHeight, contentHeight: contentHeight)
        ScrollViewReader { proxy in
            ScrollView(.vertical) {
                VStack(spacing: 0) { content() }
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { contentHeight = $0 }
            }
            .scrollBounceBehavior(.basedOnSize)
            .scrollDismissesKeyboard(.interactively)
            .frame(maxHeight: limit)
            .environment(\.goatBotDockReveal, GoatBotDockReveal { revealID = $0 })
            .onChange(of: revealID) { reveal(proxy) }
            .onChange(of: limit) { reveal(proxy) }
        }
        .layoutPriority(1)
    }

    private func reveal(_ proxy: ScrollViewProxy) {
        guard let revealID else { return }
        withAnimation(.snappy(duration: 0.2)) { proxy.scrollTo(revealID, anchor: .center) }
    }
}
