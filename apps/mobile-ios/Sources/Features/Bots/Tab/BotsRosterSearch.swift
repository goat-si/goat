import Foundation

/// Search over the loaded roster by name and by the line each bot shows (web BotSidebar.tsx:109-113).
extension BotsRosterProjection {
    static func isSearch(_ query: String) -> Bool { !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    /// Folded and hidden bots are found too. An empty query changes nothing.
    func matching(
        _ query: String, machineNamesByID: [String: String], locale: Locale, now: Date = Date()
    ) -> BotsRosterProjection {
        guard Self.isSearch(query) else { return self }
        let wanted = query.trimmingCharacters(in: .whitespacesAndNewlines)
        func matches(_ entry: BotRosterEntry) -> Bool {
            guard let bot = botsByID[entry.id] else { return false }
            if bot.name.localizedStandardContains(wanted) { return true }
            let line = BotStatusLine.resolve(
                bot, isMain: entry.kind == .main, now: now, machineNamesByID: machineNamesByID, locale: locale
            )
            return line.subtitle.localizedStandardContains(wanted)
        }
        let unpinned = sections.unpinned.filter(matches)
        return BotsRosterProjection(
            botsByID: botsByID,
            sections: BotRosterSections(
                defaultPinnedIds: sections.defaultPinnedIds, pinned: sections.pinned.filter(matches), unpinned: unpinned,
                visibleUnpinned: unpinned, hiddenCount: 0, canPinMore: sections.canPinMore,
                pinnedTotal: sections.pinnedTotal, collapsible: false, hidden: sections.hidden.filter(matches)
            ),
            hasWorkingBot: hasWorkingBot
        )
    }
}

extension BotRosterSections {
    var isEmpty: Bool { pinned.isEmpty && unpinned.isEmpty && hidden.isEmpty }
}

extension BotRosterItem {
    /// An answer nobody read yet. "Needs you" and a running reply say more and stand alone (Android BotsRosterContent.kt).
    func showsUnread(_ status: BotStatusLine) -> Bool { unreadCount > 0 && !status.needsYou && !status.working }
}
