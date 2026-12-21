import Foundation
import SwiftUI

/// Canonical GOAT 2 child-thread classification distinguishing Subagents (`task.create` / `delegate_task` /
/// `parent.threadId` / `lineageRelationship == "subagent"` / provider-native subagents) from Launched
/// Subthreads (`thread.launch` / `launchedBy.kind == "launch"` with `via != "delegate_task"`) while
/// preserving Side Chats (`sideChatOf`) distinctly.
///
/// Ground-truth contract references:
/// - `crates/goat2-contracts/src/card.rs:804-842`
/// - `apps/web/src/components/Sidebar.logic.ts:675-730,918`
/// - `packages/shared/src/threadLaunchState.ts:57-83`
/// - `packages/client-runtime/src/state/launchFold.ts:68-100`
public enum ThreadChildKind: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case subagent
    case subthread
    case sideChat

    /// Classifies a `ThreadSummary` using the canonical GOAT 2 contract precedence:
    /// 1. Side chat (`sideChatOfThreadID != nil`) -> `.sideChat` (never misclassified as subagent)
    /// 2. Subagent (`parentThreadID != nil`, `lineageRelationship == "subagent"`, or `via == "delegate_task"`) -> `.subagent`
    /// 3. Launched subthread (`launchedBy == "launch"` with `via != "delegate_task"`, or manual `.parent(...)` organization) -> `.subthread`
    /// 4. Top-level root, fork, or promoted thread -> `nil` (`PHIL-02` Default Is Silent)
    public static func classify(_ thread: ThreadSummary) -> ThreadChildKind? {
        classify(
            sideChatOfThreadID: thread.sideChatOfThreadID,
            parentThreadID: thread.parentThreadID,
            lineageRelationship: thread.lineageRelationship,
            launchedByKind: thread.launchOrigin?.kind ?? thread.launchedBy,
            launchedByVia: thread.launchOrigin?.via ?? thread.launchedByVia,
            organizedParent: thread.organizedParent
        )
    }

    public static func classify(
        sideChatOfThreadID: String?,
        parentThreadID: String?,
        lineageRelationship: String?,
        launchedByKind: String?,
        launchedByVia: String?,
        organizedParent: ThreadOrganizedParentOverride = .unspecified
    ) -> ThreadChildKind? {
        if let sideChat = sideChatOfThreadID?.trimmingCharacters(in: .whitespacesAndNewlines), !sideChat.isEmpty {
            return .sideChat
        }
        if let parent = parentThreadID?.trimmingCharacters(in: .whitespacesAndNewlines), !parent.isEmpty {
            return .subagent
        }
        if lineageRelationship?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "subagent" {
            return .subagent
        }
        let normalizedKind = launchedByKind?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let normalizedVia = launchedByVia?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        // Promoted threads belong to the user as top-level threads (`threadLaunchState.ts:57-83`, `GoatCoreThreadSummaryModels.swift:133`).
        if normalizedKind == "promotion" {
            return nil
        }
        // Remote delegated `task.create` (`launchedBy.kind == "launch"`, `via == "delegate_task"`) or legacy SQLite
        // card with non-empty launcher string + `via == "delegate_task"`.
        if let normalizedKind, !normalizedKind.isEmpty {
            if normalizedVia == "delegate_task" {
                return .subagent
            }
            return .subthread
        }
        if case .parent(let organizedID) = organizedParent,
           !organizedID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return .subthread
        }
        return nil
    }

    public static func classify(agent: AgentSnapshot) -> ThreadChildKind {
        agent.childKind
    }

    /// Geometric SF Symbol obeying `DESIGN.md` `ICON-SYSTEM-01` (zero AI-slop glyphs, never collides
    /// with `arrow.triangle.branch` used for git branches in `SubagentRow` / `ThreadListV2WorktreeGlyph`).
    public var systemImage: String {
        switch self {
        case .subagent: return "cpu"
        case .subthread: return "arrow.turn.down.right"
        case .sideChat: return "bubble.left.and.bubble.right"
        }
    }

    public func localizedLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .subagent: return isKo ? "서브에이전트" : "Subagent"
        case .subthread: return isKo ? "하위 스레드" : "Subthread"
        case .sideChat: return isKo ? "사이드 채팅" : "Side chat"
        }
    }

    public func localizedSectionHeader(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .subagent: return isKo ? "서브에이전트 (\(count))" : "Subagents (\(count))"
        case .subthread: return isKo ? "하위 스레드 (\(count))" : "Subthreads (\(count))"
        case .sideChat: return isKo ? "사이드 채팅 (\(count))" : "Side chats (\(count))"
        }
    }

    public func localizedCountPhrase(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .subagent:
            return isKo ? "서브에이전트 \(count)" : "\(count) \(count == 1 ? "subagent" : "subagents")"
        case .subthread:
            return isKo ? "하위 스레드 \(count)" : "\(count) \(count == 1 ? "subthread" : "subthreads")"
        case .sideChat:
            return isKo ? "사이드 채팅 \(count)" : "\(count) \(count == 1 ? "side chat" : "side chats")"
        }
    }

    /// Secondary badge copy for provider-native subagents without a backing GOAT thread
    /// (RN `NativeChildWorkSheet.tsx:41` / `ProviderSubagentBar.tsx:38`).
    public static func readOnlyNativeBadgeLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "읽기 전용" : "Read-only"
    }
}

/// Verified WCAG 2.2 AA (>= 4.5:1) flat opaque Light & Dark palette tokens for `ThreadChildKindBadge`.
public struct ThreadChildKindBadgeStyle: Sendable, Equatable {
    public let foreground: GoatHexColor
    public let background: GoatHexColor
    public let border: GoatHexColor

    public init(foreground: GoatHexColor, background: GoatHexColor, border: GoatHexColor) {
        self.foreground = foreground
        self.background = background
        self.border = border
    }

    public static func resolve(for kind: ThreadChildKind, isDark: Bool) -> ThreadChildKindBadgeStyle {
        switch (kind, isDark) {
        case (.subagent, false):
            // Light violet/indigo: #5B21B6 on #EFEAFE (~9.6:1 contrast)
            return ThreadChildKindBadgeStyle(
                foreground: GoatHexColor(hex: 0x5B21B6),
                background: GoatHexColor(hex: 0xEFEAFE),
                border: GoatHexColor(hex: 0xD8CCFA)
            )
        case (.subagent, true):
            // Dark violet/indigo: #D4BBFF on #251E3B (~8.8:1 contrast)
            return ThreadChildKindBadgeStyle(
                foreground: GoatHexColor(hex: 0xD4BBFF),
                background: GoatHexColor(hex: 0x251E3B),
                border: GoatHexColor(hex: 0x45366B)
            )
        case (.subthread, false):
            // Light sky/slate: #0B5394 on #E6F2FC (~7.0:1 contrast)
            return ThreadChildKindBadgeStyle(
                foreground: GoatHexColor(hex: 0x0B5394),
                background: GoatHexColor(hex: 0xE6F2FC),
                border: GoatHexColor(hex: 0xC2DDF7)
            )
        case (.subthread, true):
            // Dark sky/slate: #8CC8FF on #172A3D (~8.0:1 contrast)
            return ThreadChildKindBadgeStyle(
                foreground: GoatHexColor(hex: 0x8CC8FF),
                background: GoatHexColor(hex: 0x172A3D),
                border: GoatHexColor(hex: 0x2A4A6B)
            )
        case (.sideChat, false):
            // Neutral slate: #363E49 on #EAECF0 (~8.7:1 contrast)
            return ThreadChildKindBadgeStyle(
                foreground: GoatHexColor(hex: 0x363E49),
                background: GoatHexColor(hex: 0xEAECF0),
                border: GoatHexColor(hex: 0xDCDFE5)
            )
        case (.sideChat, true):
            // Neutral dark slate: #D5DAE4 on #2B2E35 (~9.9:1 contrast)
            return ThreadChildKindBadgeStyle(
                foreground: GoatHexColor(hex: 0xD5DAE4),
                background: GoatHexColor(hex: 0x2B2E35),
                border: GoatHexColor(hex: 0x3C404A)
            )
        }
    }
}

/// Compact semantic badge distinguishing Subagent (`서브에이전트`) vs Subthread (`하위 스레드`)
/// consistently across Threads List, Thread Agents/Children Sheet, and Inline TurnThreadCards.
public struct ThreadChildKindBadge: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    public let kind: ThreadChildKind

    public init(kind: ThreadChildKind) {
        self.kind = kind
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        let style = ThreadChildKindBadgeStyle.resolve(for: kind, isDark: colorScheme == .dark)
        let label = kind.localizedLabel(locale: effectiveLocale)
        HStack(spacing: 3.5) {
            Image(systemName: kind.systemImage)
                .font(.system(size: 10.5, weight: .semibold))
            Text(label)
                .font(GoatL10n.font(size: 12, weight: .medium, locale: effectiveLocale))
                .tracking(GoatL10n.tracking(for: 0, locale: effectiveLocale))
                .lineLimit(1)
        }
        .foregroundStyle(style.foreground.color)
        .padding(.horizontal, 6.5)
        .padding(.vertical, 2)
        .background(style.background.color, in: Capsule())
        .overlay(
            Capsule()
                .strokeBorder(style.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .fixedSize(horizontal: true, vertical: false)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

/// Quiet neutral cue shown beside `ThreadChildKindBadge(.subagent)` for provider-native read-only subagents
/// (RN `NativeChildWorkSheet.tsx:41` / `ProviderSubagentBar.tsx:38`).
public struct ThreadReadOnlyNativeBadge: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public init() {}

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        let label = ThreadChildKind.readOnlyNativeBadgeLabel(locale: effectiveLocale)
        HStack(spacing: 3) {
            Image(systemName: "eye")
                .font(.system(size: 10, weight: .medium))
            Text(label)
                .font(GoatL10n.font(size: 12, weight: .regular, locale: effectiveLocale))
                .tracking(GoatL10n.tracking(for: 0, locale: effectiveLocale))
                .lineLimit(1)
        }
        .foregroundStyle(palette.foregroundMuted.color)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(palette.groupedCard.color, in: Capsule())
        .overlay(
            Capsule()
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .fixedSize(horizontal: true, vertical: false)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

/// One grouped section inside the Thread Agents / Children Sheet separating Subagents from Launched Subthreads.
public struct ThreadAgentsSection<Item: Sendable>: Identifiable, Sendable {
    public let kind: ThreadChildKind
    public let title: String
    public let items: [Item]

    public var id: String { kind.rawValue }

    public init(kind: ThreadChildKind, title: String, items: [Item]) {
        self.kind = kind
        self.title = title
        self.items = items
    }
}

extension ThreadAgentsSection: Equatable where Item: Equatable {}

public enum ThreadAgentsGrouping {
    /// Groups live `AgentSnapshot` items into Subagents (`서브에이전트`) and Subthreads (`하위 스레드`).
    public static func sections(
        for agents: [AgentSnapshot],
        locale: Locale = GoatL10n.activeLocale
    ) -> [ThreadAgentsSection<AgentSnapshot>] {
        let subagents = agents.filter { $0.childKind != .subthread }
        let subthreads = agents.filter { $0.childKind == .subthread }
        var result: [ThreadAgentsSection<AgentSnapshot>] = []
        if !subagents.isEmpty {
            result.append(ThreadAgentsSection(
                kind: .subagent,
                title: ThreadChildKind.subagent.localizedSectionHeader(count: subagents.count, locale: locale),
                items: subagents
            ))
        }
        if !subthreads.isEmpty {
            result.append(ThreadAgentsSection(
                kind: .subthread,
                title: ThreadChildKind.subthread.localizedSectionHeader(count: subthreads.count, locale: locale),
                items: subthreads
            ))
        }
        return result
    }

    /// Groups pre-resolved `AgentSheetRow` items preserving original indices for detail/provider lookups.
    public static func indexedRowSections(
        for rows: [AgentSheetRow],
        locale: Locale = GoatL10n.activeLocale
    ) -> [ThreadAgentsSection<(index: Int, row: AgentSheetRow)>] {
        let indexed = Array(rows.enumerated().map { (index: $0.offset, row: $0.element) })
        let subagents = indexed.filter { $0.row.model.childKind != .subthread }
        let subthreads = indexed.filter { $0.row.model.childKind == .subthread }
        var result: [ThreadAgentsSection<(index: Int, row: AgentSheetRow)>] = []
        if !subagents.isEmpty {
            result.append(ThreadAgentsSection(
                kind: .subagent,
                title: ThreadChildKind.subagent.localizedSectionHeader(count: subagents.count, locale: locale),
                items: subagents
            ))
        }
        if !subthreads.isEmpty {
            result.append(ThreadAgentsSection(
                kind: .subthread,
                title: ThreadChildKind.subthread.localizedSectionHeader(count: subthreads.count, locale: locale),
                items: subthreads
            ))
        }
        return result
    }

    /// Context-aware localized sheet title reflecting whether the turn has subagents, subthreads, or both.
    public static func sheetTitle(
        for agents: [AgentSnapshot],
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        sheetTitle(
            hasSubagents: agents.contains { $0.childKind != .subthread },
            hasSubthreads: agents.contains { $0.childKind == .subthread },
            locale: locale
        )
    }

    public static func sheetTitle(
        for rows: [AgentSheetRow],
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        sheetTitle(
            hasSubagents: rows.contains { $0.model.childKind != .subthread },
            hasSubthreads: rows.contains { $0.model.childKind == .subthread },
            locale: locale
        )
    }

    public static func sheetTitle(
        hasSubagents: Bool,
        hasSubthreads: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        if hasSubagents && hasSubthreads {
            return isKo ? "에이전트 · 하위 스레드" : "Agents & Threads"
        }
        if hasSubthreads {
            return isKo ? "하위 스레드" : "Subthreads"
        }
        if hasSubagents {
            return isKo ? "서브에이전트" : "Subagents"
        }
        return isKo ? "에이전트" : "Agents"
    }
}

/// Shared section header row inside `ThreadAgentsRouteScreen` and `ThreadAgentsSheetView`.
struct ThreadAgentsSectionHeaderView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    let kind: ThreadChildKind
    let title: String

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        let style = ThreadChildKindBadgeStyle.resolve(for: kind, isDark: colorScheme == .dark)
        HStack(spacing: 6) {
            Image(systemName: kind.systemImage)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(style.foreground.color)
            Text(title)
                .font(GoatL10n.font(size: 12, weight: .semibold, locale: effectiveLocale))
                .tracking(GoatL10n.tracking(for: 0, locale: effectiveLocale))
                .foregroundStyle(style.foreground.color)
            Spacer(minLength: 0)
        }
        .padding(.top, 14)
        .padding(.bottom, 6)
        .accessibilityAddTraits(.isHeader)
    }
}
