import Foundation
import SwiftUI

/// What the cards need to show a bot and to open its chat.
public struct TurnThreadCardBots {
    /// The bot of a card's thread, from the roster.
    public var resolve: ((ThreadFeedTurnThreadCard) -> CrossThreadBot?)?
    /// The bot and the ID of its chat the card is about.
    public var open: ((CrossThreadBot, String) -> Void)?
    public var loadAvatar: BotAvatarImageLoader?

    public init(
        resolve: ((ThreadFeedTurnThreadCard) -> CrossThreadBot?)? = nil, open: ((CrossThreadBot, String) -> Void)? = nil,
        loadAvatar: BotAvatarImageLoader? = nil
    ) {
        self.resolve = resolve
        self.open = open
        self.loadAvatar = loadAvatar
    }
}

/// Where a tap on a card goes: the chat of a bot the phone lists, else the thread on its own machine. A bot only the host named
/// may be on a computer whose bots the phone does not have, and a chat opened without its computer is the first one's GOAT.
enum TurnThreadCardDestination: Equatable {
    case bot(CrossThreadBot)
    case thread(String)

    init(card: ThreadFeedTurnThreadCard, listed: CrossThreadBot?, context: TurnThreadCardsContext?) {
        if let listed, listed.machineID != nil { self = .bot(listed) } else { self = .thread(card.openThreadID(in: context)) }
    }
}

/// The two lines of a card: who the turn started or messaged, and what it said.
struct TurnThreadCardWords: Equatable {
    let title: String
    let subtitle: String

    init(card: ThreadFeedTurnThreadCard, bot: CrossThreadBot?, locale: Locale) {
        if let bot {
            title = CrossThreadCopy.sentTo(bot.name, locale)
        } else {
            title = CrossThreadText.trimmed(card.title) ?? CrossThreadCopy.anotherThread(locale)
        }
        let host = CrossThreadText.trimmed(card.hostLabel)
        // What was sent tells more than an earlier answer, and a turn that started the thread shows how it is going.
        let said = card.via == .send ? card.sent?.messagePreview.map { preview in
            CrossThreadText.trimmed(CrossThreadText.preview(preview)) ?? preview
        } : nil
        if let line = said ?? (bot == nil ? CrossThreadText.trimmed(card.excerpt) : nil) {
            subtitle = [host, line].compactMap { $0 }.joined(separator: " · ")
            return
        }
        var parts = [host, bot == nil ? CrossThreadText.trimmed(card.modelLabel) : nil].compactMap { $0 }
        if card.via == .send, bot != nil || parts.isEmpty {
            parts.append(CrossThreadCopy.messagedInTurn(locale))
        } else if parts.isEmpty {
            parts.append(GoatL10n.sourceText("Started in this turn", locale: locale))
        }
        subtitle = parts.joined(separator: " · ")
    }
}

/// Single inline card for a launched subthread or delegated subagent task in the chat feed.
public struct TurnThreadCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    public let card: ThreadFeedTurnThreadCard
    public let onOpenThread: ((String) -> Void)?
    public let context: TurnThreadCardsContext?
    public let resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)?
    public let resolveKeptOutput: (@Sendable (String) async -> String?)?
    public let bots: TurnThreadCardBots
    @State private var recoveredPlacement: (hostLabel: String?, nodeID: String?)?

    public init(
        card: ThreadFeedTurnThreadCard,
        onOpenThread: ((String) -> Void)?,
        context: TurnThreadCardsContext? = nil,
        resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)? = nil,
        resolveKeptOutput: (@Sendable (String) async -> String?)? = nil,
        bots: TurnThreadCardBots = TurnThreadCardBots()
    ) {
        self.card = card
        self.onOpenThread = onOpenThread
        self.context = context
        self.resolveLiveThread = resolveLiveThread
        self.resolveKeptOutput = resolveKeptOutput
        self.bots = bots
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var effectiveCard: ThreadFeedTurnThreadCard {
        let placed = recoveredPlacement.map { card.withPlacement(hostLabel: $0.hostLabel, nodeID: $0.nodeID) } ?? card
        return placed.enriched(with: resolveLiveThread?(placed))
    }

    /// RN `TurnThreadCards.tsx:38-44` / Web `TurnThreadCards.tsx:21-27` compact status dot & label.
    private func statusBadge(for status: ThreadListStatus, locale: Locale, isDark: Bool) -> (label: String, dot: Color) {
        switch status {
        case .working:
            return (GoatL10n.sourceText("Working", locale: locale), GoatHexColor(hex: isDark ? 0x38BDF8 : 0x0284C7).color)
        case .waiting, .approval, .input, .request, .limited:
            return (GoatL10n.sourceText("Waiting", locale: locale), GoatHexColor(hex: isDark ? 0xFBBF24 : 0xD97706).color)
        case .ready:
            return (GoatL10n.sourceText("Done", locale: locale), GoatHexColor(hex: isDark ? 0x34D399 : 0x059669).color)
        case .failed:
            return (GoatL10n.sourceText("Failed", locale: locale), GoatHexColor(hex: isDark ? 0xFB7185 : 0xE11D48).color)
        }
    }

    public var body: some View {
        let resolved = effectiveCard
        let listed = resolved.via == .send ? bots.resolve?(resolved) : nil
        let bot = resolved.via == .send ? listed ?? resolved.sent?.namedBot(machineID: resolved.nodeID) : nil
        let words = TurnThreadCardWords(card: resolved, bot: bot, locale: effectiveLocale)
        let title = words.title
        let subtitle = words.subtitle
        // Beside a bot only what is unusual shows: a bot that finished or has nothing to do says nothing.
        let statusInfo = resolved.status.flatMap { status in
            bot != nil && status == .ready ? nil : statusBadge(for: status, locale: effectiveLocale, isDark: colorScheme == .dark)
        }
        // RN `TurnThreadCards.tsx:180-207` / Web `TurnThreadCards.tsx:151-170`:
        // Neutral muted icon square + title/subtitle + compact status dot & label (+ subtle chevron).
        let rowContent = HStack(spacing: 12) {
            Group {
                if let bot {
                    BotFaceAvatarView(
                        face: bot.face, botID: bot.botID, isMain: bot.isMain, machineID: bot.machineID, size: 28,
                        eyeColor: palette.screen.color, loadAvatar: bots.loadAvatar
                    )
                } else {
                    ZStack {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .fill(palette.groupedCard.color)
                        Image(systemName: resolved.via == .send ? "bubble.left" : "arrow.up.right.circle")
                            .font(.system(size: 15, weight: .regular))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                }
            }
            .frame(width: 32, height: 32)
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(GoatL10n.font(size: 14, weight: .medium, locale: effectiveLocale))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(subtitle)
                    .font(GoatL10n.font(size: 12, weight: .regular, locale: effectiveLocale))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 6) {
                if let statusInfo {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(statusInfo.dot)
                            .frame(width: 6, height: 6)
                        Text(statusInfo.label)
                            .font(GoatL10n.font(size: 12, weight: .regular, locale: effectiveLocale))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                if onOpenThread != nil {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            .fixedSize(horizontal: true, vertical: false)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))

        let accessibilitySummary: String = {
            let open = CrossThreadCopy.open(bot?.name ?? title, effectiveLocale)
            return statusInfo.map { "\(open), \($0.label)" } ?? open
        }()

        Group {
            if let onOpenThread {
                Button {
                    switch TurnThreadCardDestination(card: resolved, listed: bots.open == nil ? nil : listed, context: context) {
                    case .bot(let bot): bots.open?(bot, resolved.threadID)
                    case .thread(let id): onOpenThread(id)
                    }
                } label: {
                    rowContent
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(accessibilitySummary)
                .accessibilityHint(subtitle)
            } else {
                rowContent
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("\(title). \(subtitle)")
            }
        }
        .task(id: card.pendingSourceItemID) {
            guard !card.placed,
                  recoveredPlacement == nil,
                  let sourceItemID = card.pendingSourceItemID,
                  let resolveKeptOutput,
                  let keptRaw = await resolveKeptOutput(sourceItemID),
                  let found = TurnThreadCardsExtractor.keptResultPlace(
                      threadID: card.threadID,
                      keptOutputRaw: keptRaw,
                      via: card.via
                  ) else {
                return
            }
            recoveredPlacement = found
        }
    }
}
