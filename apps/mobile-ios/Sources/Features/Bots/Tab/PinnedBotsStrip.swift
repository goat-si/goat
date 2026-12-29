import SwiftUI

/// The bots pinned on top of the Bots tab. Being here is what shows that a bot is pinned.
struct PinnedBotsStrip: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let bots: [(entry: BotRosterEntry, bot: BotRosterItem)]
    let onlyBot: Bool
    let status: (BotRosterItem, Bool) -> BotStatusLine
    let actions: (BotRosterEntry) -> BotRowActions
    var loadAvatar: BotAvatarImageLoader? = nil
    let onOpen: (BotRosterEntry) -> Void
    let onUnpin: (BotRosterEntry) -> Void
    let onHide: (BotRosterEntry) -> Void

    var body: some View {
        // One layout for every count, so a face keeps its identity and slides to its new place.
        PinnedBotsLayout(perRow: typeSize.isAccessibilitySize ? 2 : 3, isAccessibilitySize: typeSize.isAccessibilitySize) {
            ForEach(bots, id: \.entry.id) { item in
                let isMain = item.entry.kind == .main
                PinnedBotFace(
                    bot: item.bot, isMain: isMain, status: status(item.bot, isMain), showsStatus: onlyBot,
                    loadAvatar: loadAvatar, actions: actions(item.entry), onOpen: { onOpen(item.entry) },
                    onUnpin: { onUnpin(item.entry) }, onHide: { onHide(item.entry) }
                )
                .transition(reduceMotion ? .identity : .scale(scale: 0.6).combined(with: .opacity))
            }
        }
        .frame(maxWidth: .infinity)
    }
}

/// Rows of pinned bots, each in an equal share of the width. Four make two rows of two, as on Android (pinnedBotRows).
struct PinnedBotsLayout: Layout {
    /// Minimum inner width needed for 3 pinned bots at 96pt each before stepping down to 2 per row.
    static let threePerRowMinWidth: CGFloat = 288

    let perRow: Int
    var isAccessibilitySize: Bool = false
    var rowSpacing: CGFloat = 16

    static func resolvedPerRow(availableWidth: CGFloat, isAccessibilitySize: Bool) -> Int {
        (isAccessibilitySize || availableWidth < threePerRowMinWidth) ? 2 : 3
    }

    static func rowCounts(_ count: Int, perRow: Int) -> [Int] {
        guard count > 0 else { return [] }
        let size = count == 4 ? 2 : max(1, perRow)
        return stride(from: 0, to: count, by: size).map { min(size, count - $0) }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 360
        let heights = rows(subviews, width: width).map(\.height)
        return CGSize(width: width, height: heights.reduce(0, +) + rowSpacing * CGFloat(max(0, heights.count - 1)))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var top = bounds.minY
        for row in rows(subviews, width: bounds.width) {
            let share = bounds.width / CGFloat(row.items.count)
            for (column, item) in row.items.enumerated() {
                item.place(
                    at: CGPoint(x: bounds.minX + share * (CGFloat(column) + 0.5), y: top), anchor: .top,
                    proposal: ProposedViewSize(width: share, height: nil)
                )
            }
            top += row.height + rowSpacing
        }
    }

    private func rows(_ subviews: Subviews, width: CGFloat) -> [(items: ArraySlice<LayoutSubview>, height: CGFloat)] {
        let effectivePerRow = min(perRow, Self.resolvedPerRow(availableWidth: width, isAccessibilitySize: isAccessibilitySize))
        var start = 0
        return Self.rowCounts(subviews.count, perRow: effectivePerRow).map { count in
            let items = subviews[start..<(start + count)]
            start += count
            let share = ProposedViewSize(width: width / CGFloat(count), height: nil)
            return (ArraySlice(items), items.map { $0.sizeThatFits(share).height }.max() ?? 0)
        }
    }
}

struct PinnedBotFace: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    /// 1 at the default text size.
    @ScaledMetric(relativeTo: .footnote) private var textScale: CGFloat = 1
    let bot: BotRosterItem
    var isMain: Bool = false
    let status: BotStatusLine
    let showsStatus: Bool
    var loadAvatar: BotAvatarImageLoader? = nil
    var actions = BotRowActions()
    let onOpen: () -> Void
    var onUnpin: () -> Void = {}
    var onHide: () -> Void = {}

    var body: some View {
        BotFaceButton(name: bot.name, actions: actions, onOpen: onOpen, onPinChange: onUnpin, onHide: onHide) {
            VStack(spacing: 10) {
                BotFaceMark(bot: bot, isMain: isMain, status: status, size: 66, dot: 12, loadAvatar: loadAvatar)
                VStack(spacing: 3) {
                    Text(bot.name)
                        .font(.system(size: (showsStatus ? 15 : 14) * textScale, weight: showsStatus ? .semibold : .medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                        .multilineTextAlignment(.center)
                    if showsStatus {
                        Text(subtitle)
                            .font(.system(size: 13 * textScale))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .lineLimit(1)
                    } else {
                        // The line keeps its room when there is nothing to read, so a new message moves no face or name.
                        let unread = Text(BotL10n.unread(effectiveLocale))
                            .font(.system(size: 12 * textScale, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        if bot.showsUnread(status) { unread } else { unread.hidden() }
                    }
                }
            }
            .frame(maxWidth: .infinity)
            // Every part of the face opens the bot, moving or still, and so does the space down to the name.
            .contentShape(Rectangle())
        }
        .accessibilityLabel(openLabel)
        .accessibilityValue(isMain ? "" : GoatL10n.string(.threadsPinned, locale: effectiveLocale))
        .frame(minWidth: showsStatus ? nil : 72, maxWidth: showsStatus ? 320 : (typeSize.isAccessibilitySize ? 168 : 112))
        // Names stay readable next to each other. VoiceOver and the bot's own page have the full name.
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var subtitle: String {
        bot.showsUnread(status) ? BotL10n.unread(effectiveLocale) + " · " + status.subtitle : status.subtitle
    }

    private var openLabel: String {
        if showsStatus {
            return BotL10n.openBot(bot.name, effectiveLocale) + ". " + subtitle
        }
        if status.needsYou {
            return BotL10n.openBotNeedsYou(bot.name, effectiveLocale)
        }
        if bot.showsUnread(status) {
            return BotL10n.openBot(bot.name, effectiveLocale) + ". " + BotL10n.unread(effectiveLocale)
        }
        return BotL10n.openBot(bot.name, effectiveLocale)
    }
}
