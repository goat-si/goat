import Foundation

/// Fixed 4-tab navigation contract for GOAT 2 Native iOS.
public enum WorkspaceTab: String, CaseIterable, Identifiable, Sendable, Hashable {
    case bots
    case threads
    case inbox
    case library

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .bots:
            return "Bots"
        case .threads:
            return "Threads"
        case .inbox:
            return "Inbox"
        case .library:
            return "Library"
        }
    }

    /// SF Symbol name for tabs using system glyphs (`bots` uses `GoatBotGlyphView` custom vector).
    public var sfSymbolName: String? {
        switch self {
        case .bots:
            return nil
        case .threads:
            return "text.alignleft"
        case .inbox:
            return "tray"
        case .library:
            return "square.grid.2x2"
        }
    }

    public var usesCustomGoatGlyph: Bool {
        self == .bots
    }

    /// Exact Inbox attention dot rule: show `8pt` attention dot ONLY on `inbox` when `needsYou > 0`.
    public func showsAttentionDot(needsYouCount: Int) -> Bool {
        self == .inbox && needsYouCount > 0
    }
}
