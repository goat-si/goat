import Foundation

/// Pure Find-in-Conversation reveal helper for Bot Chat (`S2-P1-5`).
public enum GoatBotFindRevealCoordinator {
    /// Resolves the target scroll anchor ID for a Find match against the current bot rows.
    public static func resolveRowID(requestedID: String?, rows: [GoatBotChatRow]) -> String? {
        guard let raw = requestedID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty else { return nil }
        return rows.contains(where: { $0.id == raw }) ? raw : nil
    }
}
