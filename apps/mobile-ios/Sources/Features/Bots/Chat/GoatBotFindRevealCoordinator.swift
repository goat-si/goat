import Foundation

/// Pure Find-in-Conversation reveal helper for Bot Chat (`S2-P1-5`).
public enum GoatBotFindRevealCoordinator {
    /// Resolves the target scroll anchor ID for a Find match against the current bot rows. `calendar` and `unreadFirstRowID` are
    /// those of the list on screen, because a new day and the New line part a row.
    public static func resolveRowID(
        requestedID: String?, rows: [GoatBotChatRow], calendar: Calendar = .current, unreadFirstRowID: String? = nil
    ) -> String? {
        guard let raw = requestedID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty else { return nil }
        guard rows.contains(where: { $0.id == raw }) else { return nil }
        // Another bot's messages in a row show as one, which carries the id of the first.
        return goatBotFoldingPeerRows(rows, calendar: calendar, unreadFirstRowID: unreadFirstRowID).first { row in
            guard case .peer(let update) = row.kind else { return false }
            return update.messages.contains { $0.id == raw }
        }?.id ?? raw
    }
}
