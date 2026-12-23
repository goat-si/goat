import SwiftUI

/// RN `StarterPrompt` (`GoatBotEmptyChat.tsx:9-51`): monochrome SVG starter chips shown when a ready bot chat is empty.
public struct GoatBotStarterPrompt: Identifiable, Sendable, Equatable {
    public let id: String
    public let icon: GoatBotChipIconKind
    public let label: String
    public let draft: String

    public static var mainStarters: [GoatBotStarterPrompt] { starters(isMember: false) }

    public static var memberStarters: [GoatBotStarterPrompt] { starters(isMember: true) }

    public static func starters(isMember: Bool, locale: Locale = GoatL10n.activeLocale) -> [GoatBotStarterPrompt] {
        if isMember {
            return [
                prompt("status", .briefcase, BotL10n.starterStatus(locale), BotL10n.draftStatus(locale)),
                prompt("plan-next", .pencil, BotL10n.starterNextSteps(locale), BotL10n.draftNextSteps(locale)),
                prompt("routine", .repeat, BotL10n.starterRoutine(locale), BotL10n.draftRoutine(locale)),
                prompt("coding", .code, BotL10n.starterRunCoding(locale), BotL10n.draftCoding(locale)),
            ]
        }
        return [
            prompt("research", .book, BotL10n.starterResearch(locale), BotL10n.draftResearch(locale)),
            prompt("plan", .pencil, BotL10n.starterPlanDraft(locale), BotL10n.draftPlan(locale)),
            prompt("routine", .repeat, BotL10n.starterRoutine(locale), BotL10n.draftRoutine(locale)),
            prompt("coding", .code, BotL10n.starterCoding(locale), BotL10n.draftCoding(locale)),
        ]
    }

    private static func prompt(_ id: String, _ icon: GoatBotChipIconKind, _ label: String, _ draft: String) -> GoatBotStarterPrompt {
        GoatBotStarterPrompt(id: id, icon: icon, label: label, draft: draft)
    }
}

/// RN `GoatBotEmptyChat` (`apps/mobile/src/features/goat-bot/GoatBotEmptyChat.tsx`):
/// calm 56pt bot hero face, short invitation copy, and wrapping monochrome starter prompt chips
/// when the bot chat is ready and empty, or the offline message when disconnected.
struct GoatBotEmptyChatView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let botName: String
    let isConnected: Bool
    let isMember: Bool
    let canSend: Bool
    let onSelectStarter: (String) -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if !isConnected {
            Text(BotL10n.messagesWhenBackOnline(botName, copyLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 24)
                .padding(.vertical, 32)
                .frame(maxWidth: .infinity)
        } else {
            VStack(spacing: 16) {
                GoatBotGlyphView(size: 56, inkColor: palette.icon.color, eyeColor: palette.card.color)
                    .accessibilityHidden(true)

                Text(BotL10n.askBotForAnything(botName, copyLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 300)

                if canSend {
                    GoatBotCenteredWrapLayout(horizontalSpacing: 8, verticalSpacing: 8) {
                        ForEach(GoatBotStarterPrompt.starters(isMember: isMember, locale: copyLocale)) { starter in
                            Button {
                                onSelectStarter(starter.draft)
                            } label: {
                                HStack(spacing: 8) {
                                    GoatBotChipGlyph(kind: starter.icon, size: 15)
                                        .foregroundStyle(palette.icon.color)
                                    Text(starter.label)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                        .lineLimit(1)
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 8)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.card.color, in: Capsule())
                                .overlay(
                                    Capsule()
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(starter.label)
                            .accessibilityIdentifier("goat-bot-starter-\(starter.id)")
                        }
                    }
                    .padding(.top, 4)
                    .accessibilityElement(children: .contain)
                    .accessibilityLabel(BotL10n.starterPrompts(copyLocale))
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 32)
            .frame(maxWidth: .infinity)
        }
    }
}

/// Centered wrapping flow layout matching RN `flex-row flex-wrap justify-center gap-2`.
private struct GoatBotCenteredWrapLayout: Layout {
    let horizontalSpacing: CGFloat
    let verticalSpacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? 358
        let rows = computeRows(maxWidth: maxWidth, subviews: subviews)
        let totalHeight = rows.reduce(CGFloat(0)) { partial, row in
            partial + row.height
        } + CGFloat(max(0, rows.count - 1)) * verticalSpacing
        let widestRow = rows.map(\.width).max() ?? 0
        return CGSize(width: min(maxWidth, widestRow), height: totalHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let rows = computeRows(maxWidth: bounds.width, subviews: subviews)
        var y = bounds.minY
        for row in rows {
            var x = bounds.minX + max(0, (bounds.width - row.width) / 2)
            for item in row.items {
                let itemY = y + (row.height - item.size.height) / 2
                item.subview.place(
                    at: CGPoint(x: x, y: itemY),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(item.size)
                )
                x += item.size.width + horizontalSpacing
            }
            y += row.height + verticalSpacing
        }
    }

    private struct PlacedRow {
        var items: [(subview: LayoutSubview, size: CGSize)] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func computeRows(maxWidth: CGFloat, subviews: Subviews) -> [PlacedRow] {
        var rows: [PlacedRow] = []
        var current = PlacedRow()
        for subview in subviews {
            let size = subview.sizeThatFits(ProposedViewSize(width: maxWidth, height: nil))
            let projected = current.items.isEmpty ? size.width : current.width + horizontalSpacing + size.width
            if !current.items.isEmpty && projected > maxWidth {
                rows.append(current)
                current = PlacedRow()
            }
            current.items.append((subview, size))
            current.width = current.items.count == 1 ? size.width : current.width + horizontalSpacing + size.width
            current.height = max(current.height, size.height)
        }
        if !current.items.isEmpty {
            rows.append(current)
        }
        return rows
    }
}
