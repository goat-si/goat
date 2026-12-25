import SwiftUI

/// Pinned faces and rows from BotsTabScreen.tsx PinnedBotFace and BotRow, rendering each bot's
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
    @State private var pendingHideEntry: BotRosterEntry?
    @State private var pinnedWidth: CGFloat = 0

    var body: some View {
        let machineNamesByID: [String: String] = precomputedMachineNamesByID ?? Dictionary(
            machines.map { ($0.id, $0.name) },
            uniquingKeysWith: { first, _ in first }
        )
        LazyVStack(alignment: .leading, spacing: 0) {
            if !sections.pinned.isEmpty {
                pinned(machineNamesByID: machineNamesByID)
                    .padding(.horizontal, 16)
                    .padding(.top, 12)
                    .padding(.bottom, 20)
            }
            if !sections.unpinned.isEmpty {
                let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                Text(GoatL10n.string(.botsTitle, locale: effectiveLocale))
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 20)
                    .padding(.bottom, 4)
                ForEach(sections.visibleUnpinned) { entry in
                    if let bot = botsByID[entry.id] {
                        BotRosterRow(
                            bot: bot,
                            isMain: entry.kind == .main,
                            status: status(bot, isMain: entry.kind == .main, machineNamesByID: machineNamesByID),
                            canPin: sections.canPinMore && entry.kind == .member,
                            showsPin: entry.kind == .member,
                            loadAvatar: loadAvatar,
                            onOpen: { onOpen(entry) },
                            onPin: { onPin(entry) }
                        )
                        .equatable()
                        .simultaneousGesture(
                            LongPressGesture().onEnded { _ in
                                if entry.kind == .member, onHide != nil {
                                    pendingHideEntry = entry
                                }
                            }
                        )
                    }
                }
                if sections.collapsible {
                    ShowMoreChip(showAll: showAll, hiddenCount: sections.hiddenCount, action: onToggleMore)
                        .padding(.horizontal, 20)
                        .padding(.top, 8)
                        .padding(.bottom, 16)
                }
            }
            if !sections.hidden.isEmpty {
                let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                hiddenBotsSection(
                    hidden: sections.hidden,
                    machineNamesByID: machineNamesByID,
                    locale: effectiveLocale
                )
            }
        }
        .confirmationDialog(
            pendingHideEntry.flatMap { botsByID[$0.id]?.name } ?? "",
            isPresented: Binding(
                get: { pendingHideEntry != nil },
                set: { if !$0 { pendingHideEntry = nil } }
            ),
            titleVisibility: .visible
        ) {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            if let entry = pendingHideEntry, let onHide {
                Button(GoatBotHomeL10n.hideBotAction(locale: effectiveLocale)) {
                    pendingHideEntry = nil
                    onHide(entry)
                }
            }
            Button(GoatBotHomeL10n.cancel(locale: effectiveLocale), role: .cancel) {
                pendingHideEntry = nil
            }
        }
    }

    @ViewBuilder
    private func hiddenBotsSection(
        hidden: [BotRosterEntry],
        machineNamesByID: [String: String],
        locale: Locale
    ) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy(duration: 0.18)) {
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
                                canPin: false,
                                showsPin: false,
                                isHiddenBot: true,
                                loadAvatar: loadAvatar,
                                onOpen: { onOpen(entry) },
                                onPin: {}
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

    @ViewBuilder
    private func pinned(machineNamesByID: [String: String]) -> some View {
        if onlyBot, let entry = sections.pinned.first, let bot = botsByID[entry.id] {
            HStack {
                Spacer(minLength: 0)
                PinnedBotFace(
                    bot: bot,
                    isMain: true,
                    status: status(bot, isMain: true, machineNamesByID: machineNamesByID),
                    showsStatus: true,
                    loadAvatar: loadAvatar,
                    onUnpin: nil,
                    onOpen: { onOpen(entry) }
                )
                .frame(maxWidth: 320)
                Spacer(minLength: 0)
            }
        } else {
            // RN BotsTabScreen.tsx:698-701 (`flex-row flex-wrap justify-around`) & GoatBotRosterCoreView.swift:283-325:
            // Chunk pinned bots into rows of up to 3 and distribute free space evenly so 1 pinned bot is centered
            // and 2 pinned bots are balanced instead of pinned to the left track of a 3-column grid.
            let pinnedRows = Self.chunkedPinnedEntries(sections.pinned, rowSize: Self.pinnedPerRow(width: pinnedWidth))
            VStack(spacing: 0) {
                // Measured beside the faces: a row that is too wide widens its own container.
                Color.clear
                    .frame(maxWidth: .infinity)
                    .frame(height: 0)
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { pinnedWidth = $0 }
                VStack(spacing: 16) {
                    ForEach(Array(pinnedRows.enumerated()), id: \.offset) { _, row in
                        HStack(alignment: .top, spacing: 0) {
                            ForEach(row) { entry in
                                if let bot = botsByID[entry.id] {
                                    Spacer(minLength: 0)
                                    PinnedBotFace(
                                        bot: bot,
                                        isMain: entry.kind == .main,
                                        status: status(bot, isMain: entry.kind == .main, machineNamesByID: machineNamesByID),
                                        showsStatus: false,
                                        loadAvatar: loadAvatar,
                                        onUnpin: entry.kind == .member ? { onUnpin(entry) } : nil,
                                        onOpen: { onOpen(entry) }
                                    )
                                    .simultaneousGesture(
                                        LongPressGesture().onEnded { _ in
                                            if entry.kind == .member, onHide != nil {
                                                pendingHideEntry = entry
                                            }
                                        }
                                    )
                                    Spacer(minLength: 0)
                                }
                            }
                        }
                        .frame(maxWidth: .infinity)
                    }
                }
                .frame(maxWidth: .infinity)
            }
        }
    }

    /// Three faces beside each other, or as many as the width holds: the sidebar of an iPad is narrower than a phone.
    nonisolated static func pinnedPerRow(width: CGFloat) -> Int {
        width > 0 ? min(3, max(1, Int(width / PinnedBotFace.minWidth))) : 3
    }

    nonisolated static func chunkedPinnedEntries(_ entries: [BotRosterEntry], rowSize: Int = 3) -> [[BotRosterEntry]] {
        let size = max(1, rowSize)
        var rows: [[BotRosterEntry]] = []
        rows.reserveCapacity((entries.count + size - 1) / size)
        var idx = 0
        while idx < entries.count {
            let end = min(idx + size, entries.count)
            rows.append(Array(entries[idx..<end]))
            idx = end
        }
        return rows
    }
}

struct PinnedBotFace: View {
    nonisolated static let minWidth: CGFloat = 96
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let bot: BotRosterItem
    var isMain: Bool = false
    let status: BotStatusLine
    let showsStatus: Bool
    var loadAvatar: BotAvatarImageLoader? = nil
    let onUnpin: (() -> Void)?
    let onOpen: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Button(action: onOpen) {
                VStack(spacing: 10) {
                    BotFaceMark(bot: bot, isMain: isMain, status: status, size: 66, dot: 12, loadAvatar: loadAvatar)
                    VStack(spacing: 3) {
                        Text(bot.name)
                            .font(.system(size: showsStatus ? 15 : 14, weight: showsStatus ? .semibold : .medium))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        if showsStatus {
                            Text(subtitle)
                                .font(.system(size: 13))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                                .lineLimit(1)
                        } else if bot.showsUnread(status) {
                            Text(BotL10n.unread(effectiveLocale))
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                        }
                    }
                }
                .frame(maxWidth: .infinity)
                // Every part of the face opens the bot, moving or still, and so does the space down to the name.
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(openLabel)
            if let onUnpin {
                Button(action: onUnpin) {
                    HStack(spacing: 4) {
                        Image(systemName: "pin")
                            .font(.system(size: 14))
                        Text(GoatL10n.string(.threadsUnpin, locale: effectiveLocale))
                            .font(.system(size: 12))
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                    }
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: 36)
                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: 1))
                    .frame(minWidth: 48, minHeight: 48)
                }
                .buttonStyle(.plain)
                .padding(.top, 4)
                .accessibilityLabel(BotL10n.unpinBot(bot.name, effectiveLocale))
            }
        }
        .frame(minWidth: showsStatus ? nil : Self.minWidth, maxWidth: showsStatus ? 320 : 112)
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

struct BotRosterRow: View, Equatable {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let bot: BotRosterItem
    var isMain: Bool = false
    let status: BotStatusLine
    let canPin: Bool
    let showsPin: Bool
    var isHiddenBot: Bool = false
    var loadAvatar: BotAvatarImageLoader? = nil
    let onOpen: () -> Void
    let onPin: () -> Void

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    nonisolated static func == (lhs: BotRosterRow, rhs: BotRosterRow) -> Bool {
        lhs.bot == rhs.bot
            && lhs.isMain == rhs.isMain
            && lhs.status == rhs.status
            && lhs.canPin == rhs.canPin
            && lhs.showsPin == rhs.showsPin
            && lhs.isHiddenBot == rhs.isHiddenBot
    }

    var body: some View {
        HStack(spacing: 0) {
            Button(action: onOpen) {
                HStack(spacing: 14) {
                    BotFaceMark(bot: bot, isMain: isMain, status: status, size: 34, dot: 10, loadAvatar: loadAvatar)
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            Text(bot.name)
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(isHiddenBot ? palette.foregroundMuted.color : palette.foreground.color)
                                .lineLimit(1)
                            if isHiddenBot {
                                Text(GoatBotHomeL10n.hiddenBadge(locale: effectiveLocale))
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        statusLine
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.leading, 20)
                .padding(.trailing, 8)
                .padding(.vertical, 12)
                .frame(minHeight: 64)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(BotL10n.openBot(bot.name, effectiveLocale) + ". " + unreadPrefix + status.subtitle)
            if showsPin {
                Button(action: onPin) {
                    Image(systemName: "pin")
                        .font(.system(size: 15))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 48, height: 48)
                        .opacity(canPin ? 1 : 0.4)
                }
                .buttonStyle(.plain)
                .disabled(!canPin)
                .padding(.trailing, 12)
                .accessibilityLabel(BotL10n.pinBot(bot.name, effectiveLocale))
            }
        }
    }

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
                    .font(.system(size: 13, weight: status.needsYou ? .medium : .regular))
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
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize()
                }
                Text(status.subtitle)
                    .font(.system(size: 13))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            .lineLimit(1)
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
