import SwiftUI

/// The pinned strip and the rows below it, rendering each bot's
/// real custom face preset, color, emoji, or uploaded avatar image (`BotFaceAvatarView`).
struct BotsRosterColumn: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let botsByID: [String: BotRosterItem]
    let sections: BotRosterSections
    let onlyBot: Bool
    let showAll: Bool
    /// The current minute; working times are counted to it.
    let now: Date
    /// The workspace's machines; a bot's machine is named from them by id.
    let machines: [MachineSummary]
    var showMachineName: Bool = false
    var precomputedMachineNamesByID: [String: String]? = nil
    var loadAvatar: BotAvatarImageLoader? = nil
    let onOpen: (BotRosterEntry) -> Void
    let onPin: (BotRosterEntry) -> Void
    let onUnpin: (BotRosterEntry) -> Void
    let onToggleMore: () -> Void
    var hiddenOpen: Bool = false
    var onToggleHidden: (() -> Void)? = nil
    var onHide: ((BotRosterEntry) -> Void)? = nil
    var onUnhide: ((BotRosterEntry) -> Void)? = nil
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// The rows of the Bots tab's List. Only a List's rows can be swiped on every iOS we support.
    var body: some View {
        let machineNamesByID: [String: String] = precomputedMachineNamesByID ?? Dictionary(
            machines.map { ($0.id, $0.name) },
            uniquingKeysWith: { first, _ in first }
        )
        if !sections.pinned.isEmpty {
            PinnedBotsStrip(
                bots: sections.pinned.compactMap { entry in botsByID[entry.id].map { (entry, $0) } },
                onlyBot: onlyBot,
                status: { bot, isMain in status(bot, isMain: isMain, machineNamesByID: machineNamesByID) },
                actions: { actions(for: $0, pinned: true) },
                loadAvatar: loadAvatar,
                onOpen: onOpen,
                onUnpin: { change($0, onUnpin) },
                onHide: { entry in if let onHide { change(entry, onHide) } }
            )
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 12)
            .botsListRow()
        }
        if !sections.unpinned.isEmpty {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            Text(GoatL10n.string(.botsTitle, locale: effectiveLocale))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 20)
                .padding(.bottom, 4)
                .botsListRow()
            ForEach(sections.visibleUnpinned) { entry in
                if let bot = botsByID[entry.id] {
                    let actions = actions(for: entry, pinned: false)
                    BotRosterRow(
                        bot: bot,
                        isMain: entry.kind == .main,
                        status: status(bot, isMain: entry.kind == .main, machineNamesByID: machineNamesByID),
                        loadAvatar: loadAvatar,
                        onOpen: { onOpen(entry) }
                    )
                    .equatable()
                    .botRowActions(actions, onPinChange: { change(entry, onPin) }, onHide: { if let onHide { change(entry, onHide) } })
                    .swipeActions(edge: .leading, allowsFullSwipe: actions.pin != nil) {
                        // With no room left the button stays, disabled. Without one, iOS took the swipe for a tap and opened the chat.
                        if entry.kind == .member {
                            let fullAt = sections.canPinMore ? nil : sections.pinnedTotal
                            let title = BotRowActions.Pin.swipeLabel(fullAt: fullAt, effectiveLocale)
                            Button { change(entry, onPin) } label: { Label(title, systemImage: BotRowActions.Pin.pin.systemImage) }
                                .tint(ThreadRowView.swipeTint(palette, primary: actions.pin != nil))
                                .disabled(actions.pin == nil)
                        }
                    }
                    .botsListRow()
                }
            }
            if sections.collapsible {
                ShowMoreChip(showAll: showAll, hiddenCount: sections.hiddenCount, action: onToggleMore)
                    .padding(.horizontal, 20)
                    .padding(.top, 8)
                    .padding(.bottom, 16)
                    .botsListRow()
            }
        }
        if !sections.hidden.isEmpty {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            hiddenBotsSection(hidden: sections.hidden, machineNamesByID: machineNamesByID, locale: effectiveLocale)
                .botsListRow()
        }
    }

    private func actions(for entry: BotRosterEntry, pinned: Bool) -> BotRowActions {
        .resolve(entry, pinned: pinned, canPinMore: sections.canPinMore, canHide: onHide != nil)
    }

    /// A bot moves between the faces and the list at once, without a question. Reduce Motion drops the movement.
    private func change(_ entry: BotRosterEntry, _ action: (BotRosterEntry) -> Void) {
        GoatHaptics.shared.tactileStep()
        withAnimation(reduceMotion ? nil : .snappy(duration: 0.3)) { action(entry) }
    }

    @ViewBuilder
    private func hiddenBotsSection(
        hidden: [BotRosterEntry],
        machineNamesByID: [String: String],
        locale: Locale
    ) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(reduceMotion ? nil : .snappy(duration: 0.18)) {
                    onToggleHidden?()
                }
            } label: {
                HStack(spacing: 6) {
                    Text(GoatBotHomeL10n.hiddenBotsTitle(count: hidden.count, locale: locale))
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Image(systemName: hiddenOpen ? "chevron.down" : "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(hiddenOpen ? BotL10n.expanded(locale) : BotL10n.collapsed(locale))

            if hiddenOpen {
                ForEach(hidden) { entry in
                    if let bot = botsByID[entry.id] {
                        HStack(spacing: 0) {
                            BotRosterRow(
                                bot: bot,
                                isMain: false,
                                status: status(bot, isMain: false, machineNamesByID: machineNamesByID),
                                isHiddenBot: true,
                                loadAvatar: loadAvatar,
                                onOpen: { onOpen(entry) }
                            )
                            .equatable()
                            if let onUnhide {
                                Button {
                                    onUnhide(entry)
                                } label: {
                                    Image(systemName: "eye")
                                        .font(.system(size: 15))
                                        .foregroundStyle(palette.iconMuted.color)
                                        .frame(width: 48, height: 48)
                                }
                                .buttonStyle(.plain)
                                .padding(.trailing, 12)
                                .accessibilityLabel("\(GoatBotHomeL10n.unhideBotAction(locale: locale)) \(bot.name)")
                            }
                        }
                    }
                }
            }
        }
    }

    private func status(_ bot: BotRosterItem, isMain: Bool, machineNamesByID: [String: String]) -> BotStatusLine {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return BotStatusLine.resolve(
            bot,
            isMain: isMain,
            now: now,
            machineNamesByID: machineNamesByID,
            locale: effectiveLocale,
            includeMachineName: showMachineName
        )
    }
}

struct BotRosterRow: View, Equatable {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let bot: BotRosterItem
    var isMain: Bool = false
    let status: BotStatusLine
    var isHiddenBot: Bool = false
    var loadAvatar: BotAvatarImageLoader? = nil
    let onOpen: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    nonisolated static func == (lhs: BotRosterRow, rhs: BotRosterRow) -> Bool {
        lhs.bot == rhs.bot
            && lhs.isMain == rhs.isMain
            && lhs.status == rhs.status
            && lhs.isHiddenBot == rhs.isHiddenBot
    }

    var body: some View {
        Button(action: onOpen) {
            HStack(spacing: 14) {
                BotFaceMark(bot: bot, isMain: isMain, status: status, size: 34, dot: 10, loadAvatar: loadAvatar)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(bot.name)
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(isHiddenBot ? palette.foregroundMuted.color : palette.foreground.color)
                            .lineLimit(textLines)
                        if isHiddenBot {
                            Text(GoatBotHomeL10n.hiddenBadge(locale: effectiveLocale))
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    statusLine
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .frame(minHeight: 64)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(BotL10n.openBot(bot.name, effectiveLocale) + ". " + unreadPrefix + status.subtitle)
    }

    /// One line holds too little of a name or a message in very large text.
    private var textLines: Int { typeSize.isAccessibilitySize ? 2 : 1 }

    private var unreadPrefix: String { bot.showsUnread(status) ? BotL10n.unread(effectiveLocale) + " · " : "" }

    @ViewBuilder
    private var statusLine: some View {
        if status.needsYou || status.working {
            // RN `MobileBotMetaChip` (`BotsTabScreen.tsx:287-297`, `GoatBotRosterCoreView.swift:175-184`):
            // bordered capsule chip with 8pt semantic dot and single-line status text.
            HStack(spacing: 6) {
                Circle()
                    .fill(status.needsYou ? palette.attention.color : palette.statusOnline.color)
                    .frame(width: 8, height: 8)
                Text(status.subtitle)
                    .font(.footnote.weight(status.needsYou ? .medium : .regular))
                    .foregroundStyle(status.needsYou ? palette.foreground.color : palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 3)
            .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        } else {
            HStack(spacing: 0) {
                if bot.showsUnread(status) {
                    Text(unreadPrefix)
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize()
                }
                Text(status.subtitle)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            .lineLimit(textLines)
        }
    }
}

struct ShowMoreChip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let showAll: Bool
    let hiddenCount: Int
    let action: () -> Void

    var body: some View {
        HStack {
            Button(action: action) {
                Text(label)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 14)
                    .frame(minHeight: 48)
                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(label)
            Spacer(minLength: 0)
        }
    }

    private var label: String {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return showAll ? BotL10n.showLess(locale) : BotL10n.showMore(hiddenCount, locale)
    }
}

struct BotFaceMark: View {
    @Environment(\.goatPalette) private var palette
    let bot: BotRosterItem
    var isMain: Bool = false
    let status: BotStatusLine
    let size: CGFloat
    let dot: CGFloat
    var loadAvatar: BotAvatarImageLoader? = nil

    var body: some View {
        ZStack(alignment: .topTrailing) {
            BotFaceAvatarView(
                face: bot.face,
                botID: bot.id,
                isMain: isMain,
                machineID: bot.machineID,
                size: size,
                eyeColor: palette.screen.color,
                loadAvatar: loadAvatar
            )
            .moving(.init(bot, status: status))
            if status.needsYou {
                Circle()
                    .fill(palette.attention.color)
                    .frame(width: dot, height: dot)
                    .overlay(Circle().strokeBorder(palette.screen.color, lineWidth: 2))
                    .offset(x: 2, y: -2)
            }
        }
        .frame(width: size, height: size)
        .contentShape(Rectangle())
        .accessibilityHidden(true)
    }
}
