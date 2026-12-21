import Foundation
import CoreGraphics

/// Fixed 4-tab navigation contract for GOAT 2 Native iOS.
public enum WorkspaceTab: String, CaseIterable, Identifiable, Sendable, Hashable {
    case bots
    case threads
    case inbox
    case library

    public var id: String { rawValue }

    public var titleKey: GoatL10nKey {
        switch self {
        case .bots:
            return .tabBots
        case .threads:
            return .tabThreads
        case .inbox:
            return .tabInbox
        case .library:
            return .tabLibrary
        }
    }

    public var title: String {
        localizedTitle(locale: GoatL10n.activeLocale)
    }

    public func localizedTitle(locale: Locale) -> String {
        GoatL10n.string(titleKey, locale: locale)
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

    /// Exact RN `WorkspaceMuseDock` rule: Row 1 composer pill renders ONLY on Bots & Threads.
    public var showsMuseComposer: Bool {
        self == .bots || self == .threads
    }

    /// Exact RN `WorkspaceMuseDock` placeholder copy for Row 1 composer pill.
    public var museComposerPlaceholder: String? {
        localizedMuseComposerPlaceholder(locale: GoatL10n.activeLocale)
    }

    public func localizedMuseComposerPlaceholder(locale: Locale) -> String? {
        switch self {
        case .bots:
            return GoatL10n.isKoreanLocale(locale) ? "GOAT에게 메시지 보내기" : "Message GOAT"
        case .threads:
            return GoatL10n.string(.actionNewThread, locale: locale)
        case .inbox, .library:
            return nil
        }
    }

    /// Exact RN `WorkspaceMuseDock` outer radius: `28pt` with composer row, `30pt` tab bar only.
    public var museDockCornerRadius: CGFloat {
        showsMuseComposer ? 28 : 30
    }

    /// Exact Inbox attention dot rule: show `8pt` attention dot ONLY on `inbox` when `needsYou > 0`.
    public func showsAttentionDot(needsYouCount: Int) -> Bool {
        self == .inbox && needsYouCount > 0
    }
}
