import Foundation

/// Scrolling up: the pages before the ones on screen.
extension GoatBotFullViewModel {
    /// Pages read in one go while none of them shows a message. A long turn or backup/audit burst can be hundreds or thousands
    /// of hidden lines behind one reply, and a page of those changes nothing the reader could scroll to. The next scroll goes on from there.
    static let maxPagesWithoutRows = 24
    private static let largestPage = 500

    /// Loads the next older page of the chat. The messages on screen stay, and the spinner always ends.
    public func loadOlderHistory() async {
        await loadOlderHistory(maxPages: 1)
    }

    /// Loads older pages until one shows a message that was not there.
    func loadOlderHistoryUntilRowsShow() async {
        await loadOlderHistory(maxPages: Self.maxPagesWithoutRows)
    }

    private func loadOlderHistory(maxPages: Int) async {
        guard !isLoadingOlderHistory, hasOlderHistory else { return }
        let captured = generation, known = Set(rows.map(\.id))
        isLoadingOlderHistory = true
        olderHistoryError = nil
        defer {
            if captured == generation {
                isLoadingOlderHistory = false
            }
        }
        var limit = ThreadHistoryPageMerger.defaultPageLimit
        for _ in 0..<maxPages {
            guard await loadOlderPage(limit: limit, generation: captured), hasOlderHistory, !Task.isCancelled,
                  rows.allSatisfy({ known.contains($0.id) }) else { return }
            limit = min(Self.largestPage, limit * 2)
        }
    }

    /// True when the page arrived and belongs to the chat on screen.
    private func loadOlderPage(limit: Int, generation captured: Int) async -> Bool {
        guard let beforeSeq = oldestSeq, beforeSeq > 0, let bot, let chatID else { return false }
        let serviceBotID = canonicalServiceBotID(for: bot)
        do {
            let older = try await service.loadOlderChat(botID: serviceBotID, chatID: chatID, before: beforeSeq, limit: limit)
            guard captured == generation, !Task.isCancelled else { return false }
            if older.isWindow {
                hasLoadedOlderPages = true
                take(window: older, rows: windowRows(after: older, isOlder: true), isOlder: true)
                // A live page moved the chat ahead meanwhile. The way up goes on from there.
                if let start = older.oldestSeq, start > beforeSeq { return true }
            } else {
                prepend(older, serviceBotID: serviceBotID)
            }
            if let nextCursor = older.oldestSeq, nextCursor < beforeSeq {
                hasLoadedOlderPages = true
                oldestSeq = nextCursor
                hasMoreHistory = older.hasMoreHistory && nextCursor > 1
            } else if older.hasNoLines, beforeSeq > 1 {
                // Undecodable page with more history behind it: step past the undecodable boundary instead of silently truncating.
                hasLoadedOlderPages = true
                oldestSeq = beforeSeq - 1
                hasMoreHistory = beforeSeq - 1 > 1
            } else {
                // Guard against empty pages or stalled cursors so pull/scroll never spins forever.
                hasMoreHistory = false
                oldestSeq = nil
            }
            return true
        } catch {
            guard captured == generation, !(error is CancellationError), !Task.isCancelled else { return false }
            GoatCoreLog.warning("Older messages of a bot chat were not read: \(error.localizedDescription)")
            olderHistoryError = Self.message(for: error)
            return false
        }
    }

    /// A page with only the messages before the ones on screen, from a service that keeps no log.
    private func prepend(_ older: GoatBotChatSnapshot, serviceBotID: String) {
        var seen = Set(rows.map(\.id))
        let uniqueOlder = older.rows.filter { seen.insert($0.id).inserted }
        // A line on screen can repeat a report that only this page has.
        let held = GoatBotWorkResultFold.folding(
            rows, with: older.workReports, botMachineID: HostScopedThreadID.parse(serviceBotID)?.environmentID
        )
        if !uniqueOlder.isEmpty { hasLoadedOlderPages = true }
        if !uniqueOlder.isEmpty || held != rows { replaceRows(uniqueOlder + held) }
    }
}
