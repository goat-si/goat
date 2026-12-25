import SwiftUI

/// RN GoatBotSuggestTray + Recessed Precision section headers & dismiss button:
/// bounded rounded list above the composer supporting `$` skills, `@` bots/machines/threads, and `/` commands.
struct GoatBotSuggestTray: View {
    struct Section: Identifiable, Equatable {
        let id: String
        let title: String
        let items: [GoatBotSuggestion]
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let items: [GoatBotSuggestion]
    let onSelect: (GoatBotSuggestion) -> Void
    let onDismiss: (() -> Void)?
    let loadAvatar: BotAvatarImageLoader?
    /// The rows' own height, measured; the tray is never taller than its rows.
    @State private var rowsHeight: CGFloat = 0

    /// RN TRAY_MAX_HEIGHT.
    static let maxHeight: CGFloat = 220

    init(
        items: [GoatBotSuggestion],
        loadAvatar: BotAvatarImageLoader? = nil,
        onSelect: @escaping (GoatBotSuggestion) -> Void,
        onDismiss: (() -> Void)? = nil
    ) {
        self.items = items
        self.loadAvatar = loadAvatar
        self.onSelect = onSelect
        self.onDismiss = onDismiss
    }

    static func sectionTitle(for kind: GoatBotSuggestion.Kind, locale: Locale = GoatL10n.activeLocale) -> String {
        switch kind {
        case .bot: BotL10n.sectionBots(locale)
        case .machine: BotL10n.sectionMachines(locale)
        case .thread: BotL10n.sectionThreads(locale)
        case .skill: BotL10n.sectionSkills(locale)
        case .command: BotL10n.sectionCommands(locale)
        }
    }

    static func groupedSections(_ items: [GoatBotSuggestion], locale: Locale = GoatL10n.activeLocale) -> [Section] {
        var sections: [Section] = []
        for item in items {
            let title = sectionTitle(for: item.kind, locale: locale)
            if let lastIdx = sections.indices.last, sections[lastIdx].title == title {
                var updated = sections[lastIdx].items
                updated.append(item)
                sections[lastIdx] = Section(id: sections[lastIdx].id, title: title, items: updated)
            } else {
                sections.append(Section(id: "\(sections.count):\(title)", title: title, items: [item]))
            }
        }
        return sections
    }

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        viewport
            .padding(.vertical, 4)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(BotL10n.suggestions(copyLocale))
    }

    @ViewBuilder
    private var viewport: some View {
        #if os(iOS)
        ScrollView { measuredRows }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: cap)
        #else
        measuredRows
            .frame(minHeight: 0, maxHeight: cap, alignment: .top)
            .clipped()
        #endif
    }

    private var cap: CGFloat { min(Self.maxHeight, rowsHeight > 0 ? rowsHeight : Self.maxHeight) }

    private var measuredRows: some View {
        rows.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { rowsHeight = $0 }
    }

    private var rows: some View {
        let sections = Self.groupedSections(items, locale: copyLocale)
        return VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(sections.enumerated()), id: \.element.id) { index, section in
                sectionHeader(section.title, showsDismiss: index == 0 && onDismiss != nil)
                ForEach(section.items) { item in
                    suggestionRow(item)
                }
            }
        }
    }

    private func sectionHeader(_ title: String, showsDismiss: Bool) -> some View {
        HStack(spacing: 0) {
            Text(title)
                .font(.caption.weight(.bold))
                .tracking(0.8)
                .foregroundStyle(palette.foregroundMuted.color)
                .textCase(.uppercase)
                .lineLimit(1)
            Spacer(minLength: 0)
            if showsDismiss, let onDismiss {
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 24, height: 24)
                        .contentShape(Rectangle().inset(by: -10))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(BotL10n.dismissSuggestions(copyLocale))
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 8)
        .padding(.bottom, 2)
    }

    private func suggestionRow(_ item: GoatBotSuggestion) -> some View {
        Button { onSelect(item) } label: {
            HStack(spacing: 10) {
                if item.kind == .bot, let bot = item.bot {
                    BotFaceAvatarView(
                        face: bot.face,
                        botID: bot.botID,
                        isMain: bot.isMain,
                        machineID: bot.machineID,
                        size: 20,
                        eyeColor: palette.screen.color,
                        loadAvatar: loadAvatar
                    )
                    .accessibilityHidden(true)
                }
                Text(item.label)
                    .font(.footnote)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .layoutPriority(1)
                if !item.description.isEmpty {
                    Text(item.description)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Self.accessibilityLabel(item, locale: copyLocale))
    }

    /// RN accessibilityLabelOf (`GoatBotSuggestTray.tsx:14-20`).
    static func accessibilityLabel(_ item: GoatBotSuggestion, locale: Locale = GoatL10n.activeLocale) -> String {
        if item.action != nil { return "\(item.label), \(item.description)" }
        switch item.kind {
        case .bot: return BotL10n.tagBot(item.label, locale)
        case .thread: return BotL10n.mentionThread(item.label, locale)
        case .machine: return BotL10n.mentionMachine(item.label, locale)
        case .skill, .command: return BotL10n.insertItem(item.label, locale)
        }
    }
}

/// RN `GoatBotTargetChip` (`GoatBotAnsweringChip.tsx:96-130`): `"To <bot>"` chip above the bot composer
/// plus inline refusal notice when a hand-typed leading `@handle` matches no active bot.
struct GoatBotTargetChipView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let target: GoatBotComposerTarget?
    let unknownHandle: String?
    var isAmbiguousHandle = false
    var bot: GoatBotFullBot?
    var refusedCommandTarget: GoatBotComposerTarget?
    var loadAvatar: BotAvatarImageLoader?
    let onClear: () -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if target != nil || unknownHandle != nil || refusedCommandTarget != nil {
            VStack(alignment: .leading, spacing: 4) {
                if let target {
                    let name = bot.flatMap { CrossThreadText.trimmed($0.name) } ?? target.name
                    HStack(spacing: 6) {
                        BotFaceAvatarView(
                            face: bot?.face, botID: HostScopedThreadID.rawThreadID(from: target.botID),
                            isMain: bot?.isMain ?? CrossThreadBot.isMainID(HostScopedThreadID.rawThreadID(from: target.botID)),
                            machineID: bot?.machineID, size: 20, eyeColor: palette.screen.color, loadAvatar: loadAvatar
                        )
                        .accessibilityHidden(true)
                        Text(BotL10n.toBot(name, copyLocale))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .accessibilityLabel(BotL10n.sendingTo(name, copyLocale))
                        Button(action: onClear) {
                            Image(systemName: "xmark")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .frame(
                                    width: GoatTokens.Layout.minTouchTarget,
                                    height: GoatTokens.Layout.minTouchTarget
                                )
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(BotL10n.stopSendingTo(name, copyLocale))
                    }
                    .padding(.leading, 12)
                    .background(palette.card.color, in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                }
                if let refusal = refusedCommandTarget.map({ CrossThreadCopy.commandRefused($0.name, copyLocale) })
                    ?? unknownHandle.map({
                        isAmbiguousHandle ? BotL10n.severalBots(named: $0, copyLocale) : BotL10n.noActiveBot(named: $0, copyLocale)
                    }) {
                    Text(refusal)
                        .font(.caption)
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
