import Foundation

extension GoatBotFullViewModel {
    /// Loads the next older history page before `oldestSeq`, prepending deduplicated rows while
    /// preserving live/newer messages and guaranteeing `isLoadingOlderHistory` always clears.
    public func loadOlderHistory() async {
        guard !isLoadingOlderHistory,
              hasMoreHistory,
              let beforeSeq = oldestSeq,
              beforeSeq > 0,
              let bot,
              let chatID else {
            return
        }
        let captured = generation
        let serviceBotID = canonicalServiceBotID(for: bot)
        isLoadingOlderHistory = true
        olderHistoryError = nil
        defer {
            if captured == generation {
                isLoadingOlderHistory = false
            }
        }
        do {
            let older = try await service.loadOlderChat(
                botID: serviceBotID,
                chatID: chatID,
                before: beforeSeq
            )
            guard captured == generation, !Task.isCancelled else { return }

            var seen = Set(rows.map(\.id))
            var uniqueOlder: [GoatBotChatRow] = []
            uniqueOlder.reserveCapacity(older.rows.count)
            for row in older.rows where seen.insert(row.id).inserted {
                uniqueOlder.append(row)
            }
            if !uniqueOlder.isEmpty {
                hasLoadedOlderPages = true
                replaceRows(uniqueOlder + rows)
            }

            if let nextCursor = older.oldestSeq, nextCursor < beforeSeq {
                hasLoadedOlderPages = true
                oldestSeq = nextCursor
                hasMoreHistory = older.hasMoreHistory && nextCursor > 1
            } else {
                // Guard against empty pages or stalled cursors so pull/scroll never spins forever.
                hasMoreHistory = false
                oldestSeq = nil
            }
        } catch {
            guard captured == generation, !(error is CancellationError), !Task.isCancelled else { return }
            olderHistoryError = Self.message(for: error)
        }
    }
}
