import SwiftUI
#if canImport(UIKit)
import UIKit
#endif
#if canImport(AppKit)
import AppKit
#endif

// MARK: - Shared Helpers

public enum PullRequestClipboardHelper {
    public static func copy(_ text: String) {
        GoatSecurePasteboard.copy(text, sensitivity: .auto())
    }
}

public enum PullRequestColorHelper {
    /// Parses a 6-character hex string (with or without leading `#`) into a `GoatHexColor`.
    public static func hexColor(hex raw: String?) -> GoatHexColor? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleaned = trimmed.hasPrefix("#") ? String(trimmed.dropFirst()) : trimmed
        guard cleaned.count == 6, let value = UInt32(cleaned, radix: 16) else { return nil }
        return GoatHexColor(hex: value)
    }

    /// Parses a 6-character hex string (with or without leading `#`) into a `Color`.
    public static func color(hex raw: String?, fallback: Color) -> Color {
        hexColor(hex: raw)?.color ?? fallback
    }
}

public enum PullRequestTimeFormatting {
    public static func relativeLabel(fromMs timestampMs: UInt64) -> String {
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000))
        return ReviewAndDecisionsFormatting.relativeTime(fromMs: timestampMs, nowMs: nowMs)
    }
}

// MARK: - Shared Visual Components

/// Circular 16-32pt author avatar matching RN `PullRequestAvatar` (`PullRequestPresentation.tsx:48-71`).
public struct PullRequestAvatarView: View {
    @Environment(\.goatPalette) private var palette
    public let login: String?
    public let avatarUrl: String?
    public let size: CGFloat

    @State private var loadedImage: GoatCachedImage?
    @State private var loadedKey: String?

    public init(login: String?, avatarUrl: String? = nil, size: CGFloat = 20) {
        self.login = login
        self.avatarUrl = avatarUrl
        self.size = size
    }

    private var initial: String {
        let trimmed = (login ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.first.map { String($0).uppercased() } ?? "?"
    }

    private var maxPixelDimension: Int {
        max(48, Int(ceil(size * 3)))
    }

    public var body: some View {
        let url = avatarUrl.flatMap(URL.init(string:))
        let cacheKey = url.map { GoatImageCache.urlCacheKey(for: $0, maxPixelDimension: maxPixelDimension) }
        let cached = (cacheKey != nil && loadedKey == cacheKey ? loadedImage : nil)
            ?? cacheKey.flatMap { GoatImageCache.shared.cachedImage(forKey: $0) }
        ZStack {
            Circle()
                .fill(palette.groupedCard.color)
            if let cached {
                cached.swiftUIImage.resizable().scaledToFill()
            } else {
                initialLabel
            }
        }
        .frame(width: size, height: size)
        .clipShape(Circle())
        .accessibilityHidden(true)
        .task(id: cacheKey) {
            guard let url, let cacheKey else {
                loadedKey = nil
                loadedImage = nil
                return
            }
            if let hit = GoatImageCache.shared.cachedImage(forKey: cacheKey) {
                loadedKey = cacheKey
                loadedImage = hit
                return
            }
            let decoded = await GoatImageCache.shared.load(
                url: url,
                key: cacheKey,
                maxPixelDimension: maxPixelDimension
            )
            guard !Task.isCancelled else { return }
            loadedKey = cacheKey
            loadedImage = decoded
        }
    }

    private var initialLabel: some View {
        Text(initial)
            .font(.system(size: max(12, size * 0.5), weight: .semibold))
            .foregroundStyle(palette.foregroundMuted.color)
    }
}

/// Leading 20pt PR status glyph + optional conflict overlay (`PullRequestStatus.ts:12-58`).
public struct PullRequestStatusGlyphView: View {
    @Environment(\.goatPalette) private var palette
    public let state: PrState?
    public let isDraft: Bool
    public let mergeability: PrMergeableState
    public let size: CGFloat

    public init(
        state: PrState?,
        isDraft: Bool = false,
        mergeability: PrMergeableState = .unknown,
        size: CGFloat = 18
    ) {
        self.state = state
        self.isDraft = isDraft
        self.mergeability = mergeability
        self.size = size
    }

    private var symbolName: String {
        switch state {
        case .merged: return "arrow.triangle.merge"
        case .closed: return "xmark.circle"
        case .draft: return "arrow.triangle.pull"
        case .open, .none: return "arrow.triangle.pull"
        }
    }

    private var tint: Color {
        switch state {
        case .merged: return palette.prMerged.color
        case .closed: return palette.prClosed.color
        case .draft: return palette.prDraft.color
        case .open: return isDraft ? palette.prDraft.color : palette.prOpen.color
        case .none: return palette.iconMuted.color
        }
    }

    private var showsConflictBadge: Bool {
        state == .open && !isDraft && mergeability == .conflicting
    }

    public var body: some View {
        ZStack(alignment: .bottomTrailing) {
            Image(systemName: symbolName)
                .font(.system(size: size, weight: .semibold))
                .foregroundStyle(tint)
                .accessibilityHidden(true)
            if showsConflictBadge {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: max(10, size * 0.58), weight: .bold))
                    .foregroundStyle(palette.warning.color)
                    .background(Circle().fill(palette.card.color))
                    .offset(x: 3, y: 3)
                    .accessibilityHidden(true)
            }
        }
        .frame(width: size + 4, height: size + 4)
        .accessibilityHidden(true)
    }
}

/// Compact `+additions −deletions` diff stats (`PullRequestPresentation.tsx:73-95`).
public struct PullRequestDiffStatsView: View {
    @Environment(\.goatPalette) private var palette
    public let additions: Int
    public let deletions: Int
    public let compact: Bool

    public init(additions: Int, deletions: Int, compact: Bool = true) {
        self.additions = additions
        self.deletions = deletions
        self.compact = compact
    }

    public var body: some View {
        if additions > 0 || deletions > 0 || !compact {
            HStack(spacing: 4) {
                if additions > 0 || !compact {
                    Text("+\(additions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.diffAddForeground.color)
                        .goatTabularDigits()
                }
                if deletions > 0 || !compact {
                    Text("\u{2212}\(deletions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.diffRemoveForeground.color)
                        .goatTabularDigits()
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel(GoatL10n.sourceText("\(additions) additions, \(deletions) deletions"))
        }
    }
}

/// Label pill with optional 6pt hex color dot (`PullRequestLabels.tsx:14-60`, `PullRequestListRow.tsx:143-165`).
public struct PullRequestLabelPillView: View {
    @Environment(\.goatPalette) private var palette
    public let label: PullRequestLabelItem
    public let maxWidth: CGFloat

    public init(label: PullRequestLabelItem, maxWidth: CGFloat = 160) {
        self.label = label
        self.maxWidth = maxWidth
    }

    public var body: some View {
        let dotHex = PullRequestColorHelper.hexColor(hex: label.color)
        let dotColor = dotHex?.color ?? palette.iconMuted.color
        let pillBackground = palette.prLabelBadgeBackground(dotHex: dotHex)
        HStack(spacing: 5) {
            if label.color != nil {
                Circle()
                    .fill(dotColor)
                    .frame(width: 6, height: 6)
            }
            Text(label.name)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .frame(maxWidth: maxWidth, alignment: .leading)
        .background(pillBackground.color)
        .clipShape(Capsule())
        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
    }
}

/// Reactions bar + smiling-face add-reaction menu (`PullRequestReactions.tsx:34-199`).
public struct PullRequestReactionsBarView: View {
    @Environment(\.goatPalette) private var palette
    public let reactions: [PullRequestReactionSummary]
    public let canReact: Bool
    public let onToggle: (PullRequestReactionKind, Bool) -> Void

    public init(
        reactions: [PullRequestReactionSummary],
        canReact: Bool,
        onToggle: @escaping (PullRequestReactionKind, Bool) -> Void
    ) {
        self.reactions = reactions
        self.canReact = canReact
        self.onToggle = onToggle
    }

    private var orderedReactions: [PullRequestReactionSummary] {
        PullRequestReactionKind.allCases.compactMap { kind in
            reactions.first { $0.content == kind && $0.count > 0 }
        }
    }

    public var body: some View {
        HStack(spacing: 6) {
            ForEach(orderedReactions) { item in
                Button {
                    guard canReact else { return }
                    onToggle(item.content, !item.viewerHasReacted)
                } label: {
                    HStack(spacing: 4) {
                        Text(item.content.emoji)
                            .font(GoatTokens.Typography.caption)
                        Text("\(item.count)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foreground.color)
                            .goatTabularDigits()
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(item.viewerHasReacted ? palette.rowSelected.color : palette.groupedCard.color)
                    .clipShape(Capsule())
                    .overlay(
                        Capsule().strokeBorder(
                            item.viewerHasReacted ? palette.primary.color : palette.border.color,
                            lineWidth: GoatTokens.Layout.hairlineWidth
                        )
                    )
                }
                .buttonStyle(.plain)
                .disabled(!canReact)
                .accessibilityLabel("\(item.content.accessibilityLabel), \(item.count)")
            }

            if canReact {
                Menu {
                    ForEach(PullRequestReactionKind.allCases) { kind in
                        let active = reactions.first { $0.content == kind }?.viewerHasReacted == true
                        Button {
                            onToggle(kind, !active)
                        } label: {
                            Label("\(kind.emoji) \(kind.accessibilityLabel)", systemImage: active ? "checkmark" : "plus")
                        }
                    }
                } label: {
                    Image(systemName: "face.smiling")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 28, height: 28)
                        .background(palette.groupedCard.color)
                        .clipShape(Circle())
                }
                .accessibilityLabel(ForgeText.addReaction.string())
            }
        }
    }
}

/// Shared `@mention` / `#ref` / `!ref` completion tray (`PullRequestMentionSuggestions.tsx:10-123`).
public struct PullRequestCompletionSuggestionsView: View {
    @Environment(\.goatPalette) private var palette
    public let triggerPrefix: String
    public let items: [PullRequestFilterOptionItem]
    public let isLoading: Bool
    public let errorMessage: String?
    public let onSelect: (PullRequestFilterOptionItem) -> Void

    public init(
        triggerPrefix: String,
        items: [PullRequestFilterOptionItem],
        isLoading: Bool,
        errorMessage: String? = nil,
        onSelect: @escaping (PullRequestFilterOptionItem) -> Void
    ) {
        self.triggerPrefix = triggerPrefix
        self.items = items
        self.isLoading = isLoading
        self.errorMessage = errorMessage
        self.onSelect = onSelect
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if isLoading && items.isEmpty {
                HStack(spacing: 8) {
                    ProgressView()
                        .tint(palette.primary.color)
                    Text(ForgeText.searchingMentions.string())
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(10)
            } else if let errorMessage, items.isEmpty {
                Text(errorMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(10)
            } else if items.isEmpty {
                Text(triggerPrefix == "@" ? ForgeText.noPeople.string() : ForgeText.noReferences.string())
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(10)
            } else {
                ForEach(Array(items.prefix(6).enumerated()), id: \.element.id) { index, item in
                    if index > 0 {
                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(height: GoatTokens.Layout.hairlineWidth)
                    }
                    Button {
                        onSelect(item)
                    } label: {
                        HStack(spacing: 8) {
                            if triggerPrefix == "@" {
                                PullRequestAvatarView(login: item.label, avatarUrl: item.avatarUrl, size: 22)
                            }
                            VStack(alignment: .leading, spacing: 1) {
                                Text(triggerPrefix == "@" ? "@\(item.label)" : item.label)
                                    .font(GoatTokens.Typography.rowTitle)
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                if let subtitle = item.subtitle, !subtitle.isEmpty {
                                    Text(subtitle)
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .lineLimit(1)
                                }
                            }
                            Spacer(minLength: 4)
                            if let stateBadge = item.stateBadge, !stateBadge.isEmpty {
                                Text(stateBadge)
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// Detects an active `@`, `#`, or `!` completion token at the end of a draft string.
public enum PullRequestMentionDetector {
    public struct ActiveToken: Sendable, Equatable {
        public let sigil: String
        public let query: String
    }

    public static func detect(in text: String, allowMentions: Bool, referenceSigils: [String]) -> ActiveToken? {
        guard !text.isEmpty else { return nil }
        let lastTokenStart: String.Index
        if let space = text.lastIndex(where: \.isWhitespace) {
            lastTokenStart = text.index(after: space)
        } else {
            lastTokenStart = text.startIndex
        }
        guard lastTokenStart < text.endIndex else { return nil }
        let token = text[lastTokenStart...]
        guard let first = token.first else { return nil }
        let sigil = String(first)
        let allowed = (allowMentions && sigil == "@") || referenceSigils.contains(sigil)
        guard allowed else { return nil }
        let query = String(token.dropFirst())
        guard query.count <= 64 else { return nil }
        return ActiveToken(sigil: sigil, query: query)
    }

    /// Puts the item in the place of the token `text` ends with now. The text can have changed since `token` was found, so a position
    /// from then may lie outside of it. Without such a token the text stays as it is.
    public static func apply(item: PullRequestFilterOptionItem, to text: String, token: ActiveToken) -> String {
        let isMention = token.sigil == "@"
        guard detect(in: text, allowMentions: isMention, referenceSigils: isMention ? [] : [token.sigil]) != nil else { return text }
        let before = text.lastIndex(where: \.isWhitespace).map { text[...$0] } ?? ""
        return before + (isMention ? "@\(item.value) " : "\(item.value) ")
    }
}
