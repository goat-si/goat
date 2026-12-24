import Foundation

/// Where a bot's chat opens when a thread route turns out to be its conversation.
enum BotChatPlacement {
    /// The workspace page under the Bots tab, as a list, a notification or a link from outside opens it.
    case root
    /// Above the page with the link, so Back returns there.
    case linked
    /// In place of the page on top, which must not come back.
    case replacingTop
}

extension GoatNavigator {
    /// Opens Bot Chat when the route is a bot's own conversation. Nil when it is not, and the caller opens the route as it is.
    func openBotChat(insteadOf route: GoatRoute, _ placement: BotChatPlacement, closingSheets: Bool = false) -> Bool? {
        guard case .thread(.existing(let ref)) = route, let botThreads, canOpen(.goatBot) else { return nil }
        switch botThreads.botThreadResolution(of: ref) {
        case .thread, .unknown: return nil
        case .ambiguous:
            linkAlert = .ambiguousThread
            return false
        case .bot(let conversation):
            // At the root the sheets close with the page they lie on, or everything stays.
            if closingSheets, placement != .root, !closeSheets() { return false }
            guard showBotChat(conversation.route, placement, isShown: { botThreads.shows($0, botOf: conversation) }) else { return false }
            BotChatTabSelectionStore.shared.request(conversation)
            return true
        }
    }

    /// Whether a thread route is a bot's own conversation.
    func isBotChat(_ route: GoatRoute) -> Bool {
        guard case .thread(.existing(let ref)) = route, case .bot? = botThreads?.botThreadResolution(of: ref) else { return false }
        return true
    }

    /// Shows the chat. A page that already shows it is kept, with what the person typed there.
    @discardableResult
    func showBotChat(_ chat: GoatRoute, _ placement: BotChatPlacement, isShown: (GoatRoute) -> Bool) -> Bool {
        guard placement != .root, !usesColumns else {
            return selectDetail(path.first.flatMap { isShown($0) ? $0 : nil } ?? chat)
        }
        if let top = presentations.indices.last {
            let pages = [presentations[top].root] + presentations[top].path
            if pages.last.map(isShown) == true { return true }
            if pages.count > 1, isShown(pages[pages.count - 2]) {
                let count = presentations[top].path.count
                presentations[top].path.removeLast()
                return presentations[top].path.count < count
            }
        }
        if path.suffix(2).contains(where: isShown) {
            guard closeSheets() else { return false }
            if path.last.map(isShown) != true { path.removeLast() }
            return path.last.map(isShown) == true
        }
        if placement == .replacingTop, presentations.isEmpty, !path.isEmpty {
            path[path.count - 1] = chat
            return path.last == chat
        }
        return push(chat)
    }

    /// Opens the page of the thread itself above the current one, also for a bot's conversation. A secret can only be typed there.
    @discardableResult
    func openThreadPage(_ ref: GoatThreadRef) -> Bool { push(.thread(.existing(ref))) }

    private func closeSheets() -> Bool {
        if !presentations.isEmpty { presentations = [] }
        return presentations.isEmpty
    }
}
