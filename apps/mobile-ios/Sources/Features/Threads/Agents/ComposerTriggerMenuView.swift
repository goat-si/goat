import SwiftUI

public struct ComposerTriggerMenuView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.crossThreadBotAvatar) private var loadBotAvatar
    @Environment(\.locale) private var locale
    private let kind: ComposerTriggerKind?
    private let rows: [ComposerTriggerRow]
    private let emptyMessage: String
    /// Inline search error shown at the top of the list even while other rows remain visible
    /// (RN `ComposerCommandPopover.tsx:405-425`).
    private let errorMessage: String?
    private let onSelect: (ComposerTriggerRow) -> Void
    private let onDismiss: () -> Void
    /// RN ComposerCommandPopover "Retry" (accessibility "Retry search", ComposerCommandPopover.tsx:403-418, 474-483),
    /// shown under a search error; nil hides it.
    private let onRetry: (() -> Void)?

    public init(
        kind: ComposerTriggerKind?,
        rows: [ComposerTriggerRow],
        emptyMessage: String,
        errorMessage: String? = nil,
        onSelect: @escaping (ComposerTriggerRow) -> Void,
        onDismiss: @escaping () -> Void,
        onRetry: (() -> Void)? = nil
    ) {
        self.kind = kind
        self.rows = rows
        self.emptyMessage = emptyMessage
        self.errorMessage = errorMessage
        self.onSelect = onSelect
        self.onDismiss = onDismiss
        self.onRetry = onRetry
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        Group {
            if rows.isEmpty {
                emptyRow
            } else {
                rowViewport
            }
        }
        // RN `ComposerCommandPopover` (`GlassSurface` default `liquidGlass = false`, INV-06):
        // crisp opaque popover card (`16pt` radius, `0.5pt` border, grounded drop shadow).
        .background(palette.card.color, in: shape)
        .clipShape(shape)
        .overlay {
            shape.strokeBorder(palette.border.color, lineWidth: 0.5)
        }
        .shadow(
            color: Color.black.opacity(colorScheme == .dark ? 0.36 : 0.08),
            radius: 16,
            y: 8
        )
        .accessibilityElement(children: .contain)
        .accessibilityLabel(menuLabel)
    }

    /// The header of rows without a section of their own.
    static func fallbackHeader(for kind: ComposerTriggerKind?) -> ComposerTriggerHeader? {
        switch kind {
        case .slashCommand: .commands
        case .skill: .skills
        case .path: .mentions
        case .pullRequest: .pullRequests
        case nil: nil
        }
    }

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var fallbackSection: String? { Self.fallbackHeader(for: kind)?.title(copyLocale) }
    private var menuLabel: String { (Self.fallbackHeader(for: kind) ?? .suggestions).title(copyLocale) }

    private var rowStack: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let errorMessage, !errorMessage.isEmpty {
                inlineErrorRow(errorMessage)
            }
            ForEach(Array(sections.enumerated()), id: \.offset) { sectionIndex, section in
                sectionHeader(section.title ?? fallbackSection, showsDismiss: sectionIndex == 0)
                ForEach(Array(section.rows.enumerated()), id: \.offset) { rowIndex, row in
                    let last = sectionIndex == sections.count - 1 && rowIndex == section.rows.count - 1
                    menuRow(row, isLast: last)
                }
            }
        }
    }

    private func inlineErrorRow(_ message: String) -> some View {
        HStack(spacing: 8) {
            Text(message)
                .agentText(size: 12, relativeTo: .caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let onRetry {
                retryButton(action: onRetry)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
    }

    /// RN caps the menu at 220 and scrolls. ImageRenderer does not paint ScrollView
    /// contents, so the headless proof clips the same stack. iOS keeps the scroller.
    @ViewBuilder
    private var rowViewport: some View {
        #if os(iOS)
        ScrollView(showsIndicators: false) { rowStack }
            .frame(maxHeight: 220)
        #else
        rowStack
        #endif
    }

    private struct Section {
        var title: String?
        var rows: [ComposerTriggerRow]
    }

    private var sections: [Section] {
        var grouped: [Section] = []
        for row in rows {
            if let index = grouped.indices.last, grouped[index].title == row.section {
                grouped[index].rows.append(row)
            } else {
                grouped.append(Section(title: row.section, rows: [row]))
            }
        }
        return grouped
    }

    /// RN `ComposerCommandPopover.tsx:378-393`: `12pt` xmark keeping the header compact without overlapping row 0.
    private var dismissButton: some View {
        Button(action: onDismiss) {
            Image(systemName: "xmark")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 24, height: 24)
                .contentShape(Rectangle().inset(by: -6))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Dismiss suggestions"))
    }

    private var emptyRow: some View {
        VStack(alignment: .leading, spacing: 0) {
            sectionHeader(fallbackSection, showsDismiss: true)
            HStack(spacing: 8) {
                Text(emptyMessage)
                    .agentText(size: 12, relativeTo: .caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let onRetry {
                    retryButton(action: onRetry)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
        }
    }

    func retryButton(action: @escaping () -> Void) -> some View {
        RetryButton(action: action)
    }

    private struct RetryButton: View {
        @Environment(\.goatPalette) private var palette
        let action: () -> Void

        var body: some View {
            Button(action: action) {
                Text(GoatL10n.sourceText("Retry"))
                    .agentText(size: 12, weight: .medium, relativeTo: .caption)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: true, vertical: false)
                    .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Retry search"))
        }
    }

    /// RN `ComposerCommandPopover.tsx:427-447`: `px-3.5 pt-2.5 pb-1`, `text-3xs` (12pt floor per DESIGN.md) bold tracking 0.8 uppercase.
    @ViewBuilder
    private func sectionHeader(_ title: String?, showsDismiss: Bool) -> some View {
        if title != nil || showsDismiss {
            HStack(spacing: 0) {
                if let title {
                    Text(title)
                        .agentText(size: 12, weight: .bold, relativeTo: .caption)
                        .tracking(0.8)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(.uppercase)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                if showsDismiss {
                    dismissButton
                }
            }
            .padding(.horizontal, 14)
            .padding(.top, 10)
            .padding(.bottom, 4)
        }
    }

    private func menuRow(_ row: ComposerTriggerRow, isLast: Bool) -> some View {
        Button {
            onSelect(row)
        } label: {
            HStack(spacing: 10) {
                rowIcon(row)
                    .frame(width: 16, height: 16)
                rowTitle(row)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .layoutPriority(1)
                if let subtitle = row.subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .agentText(size: 12, relativeTo: .caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    Spacer(minLength: 0)
                }
                if let prefix = trailingPrefix(row) {
                    Text(prefix)
                        .agentText(size: 12, relativeTo: .caption)
                        .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .layoutPriority(1)
                }
                if let badge = row.trailingBadge, !badge.isEmpty {
                    Text(badge)
                        .agentText(size: 12, weight: .medium, relativeTo: .caption)
                        .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .layoutPriority(1)
                        .accessibilityLabel(row.spokenBadge ?? badge)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            .overlay(alignment: .bottom) {
                if !isLast {
                    Rectangle().fill(palette.hairlineColor).frame(height: 0.5)
                }
            }
        }
        .buttonStyle(ComposerTriggerRowButtonStyle())
        .disabled(row.isInert)
        .accessibilityHint(row.isInactive ? (row.subtitle ?? "") : "")
    }

    @ViewBuilder
    private func rowIcon(_ row: ComposerTriggerRow) -> some View {
        if let bot = row.bot {
            BotFaceAvatarView(
                face: bot.face, botID: bot.botID, isMain: bot.isMain, machineID: bot.machineID, size: 20, eyeColor: palette.card.color,
                loadAvatar: loadBotAvatar
            )
        } else if let surfaceKind = ComposerSurfaceUseKind.resolve(symbol: row.symbol, rowID: row.id) {
            ComposerSurfaceUseIconView(kind: surfaceKind, size: 15, color: palette.iconMuted.color)
        } else if !row.symbol.isEmpty {
            Image(systemName: row.symbol)
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
        } else {
            Color.clear
        }
    }

    @ViewBuilder
    private func rowTitle(_ row: ComposerTriggerRow) -> some View {
        if kind == .slashCommand, row.title.hasPrefix("/skill:") {
            let name = String(row.title.dropFirst("/skill:".count))
            (Text("/skill:").foregroundStyle(palette.foregroundMuted.color)
                + Text(name).foregroundStyle(row.isInactive ? palette.foregroundMuted.color : palette.foreground.color))
                .agentText(size: 16, weight: .medium, relativeTo: .callout)
        } else {
            Text(row.title)
                .agentText(size: 16, weight: .medium, relativeTo: .callout)
                .foregroundStyle(row.isInactive ? palette.foregroundMuted.color : palette.foreground.color)
        }
    }

    private func trailingPrefix(_ row: ComposerTriggerRow) -> String? {
        if case .insertPrefix(let value) = row.action { return value }
        return nil
    }
}

private struct ComposerTriggerRowButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(configuration.isPressed ? 0.6 : 1)
    }
}
