import SwiftUI

// MARK: - Shared Status Indicator Helpers (Checks & Review)

public struct PullRequestIndicatorIcon: Sendable, Equatable {
    public let symbolName: String
    public let accessibilityLabel: String
    public let tone: Tone

    public enum Tone: Sendable, Equatable {
        case online
        case danger
        case warning
        case muted
    }

    public func color(in palette: GoatColorPalette) -> Color {
        switch tone {
        case .online: return palette.statusOnline.color
        case .danger: return palette.danger.color
        case .warning: return palette.warning.color
        case .muted: return palette.iconMuted.color
        }
    }
}

public enum PullRequestIndicatorResolver {
    public static func checksIndicator(for state: PrCheckRollupState) -> PullRequestIndicatorIcon? {
        switch state {
        case .empty:
            return nil
        case .passing:
            return PullRequestIndicatorIcon(
                symbolName: "checkmark.circle.fill",
                accessibilityLabel: GoatL10n.sourceText("Checks passing"),
                tone: .online
            )
        case .failing:
            return PullRequestIndicatorIcon(
                symbolName: "xmark.circle.fill",
                accessibilityLabel: GoatL10n.sourceText("Checks failing"),
                tone: .danger
            )
        case .pending:
            return PullRequestIndicatorIcon(
                symbolName: "clock.fill",
                accessibilityLabel: GoatL10n.sourceText("Checks pending"),
                tone: .warning
            )
        case .cancelled:
            return PullRequestIndicatorIcon(
                symbolName: "minus.circle.fill",
                accessibilityLabel: GoatL10n.sourceText("Checks cancelled"),
                tone: .muted
            )
        }
    }

    public static func reviewIndicator(
        decision: PullRequestListReviewStatus,
        viewerReviewRequested: Bool
    ) -> PullRequestIndicatorIcon? {
        switch decision {
        case .approved:
            return PullRequestIndicatorIcon(
                symbolName: "checkmark.bubble.fill",
                accessibilityLabel: GoatL10n.sourceText("Approved"),
                tone: .online
            )
        case .changesRequested:
            return PullRequestIndicatorIcon(
                symbolName: "exclamationmark.bubble.fill",
                accessibilityLabel: GoatL10n.sourceText("Changes requested"),
                tone: .danger
            )
        case .reviewRequired:
            return PullRequestIndicatorIcon(
                symbolName: "eye",
                accessibilityLabel: viewerReviewRequested ? GoatL10n.sourceText("Your review requested") : GoatL10n.sourceText("Review required"),
                tone: .warning
            )
        case .none:
            guard viewerReviewRequested else { return nil }
            return PullRequestIndicatorIcon(
                symbolName: "eye",
                accessibilityLabel: GoatL10n.sourceText("Your review requested"),
                tone: .warning
            )
        }
    }
}

// MARK: - RN-Exact Pull Request List Row (`PullRequestListRow.tsx`)

public struct PullRequestListRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL

    public let entry: PullRequestListEntry
    public let canMutate: Bool
    public let isBusy: Bool
    public let showSeparator: Bool
    public let onSelect: () -> Void
    public let onRequestReview: () -> Void
    public let onRequestMutation: (PullRequestMutationAction) -> Void

    public init(
        entry: PullRequestListEntry,
        canMutate: Bool = true,
        isBusy: Bool = false,
        showSeparator: Bool = true,
        onSelect: @escaping () -> Void,
        onRequestReview: @escaping () -> Void = {},
        onRequestMutation: @escaping (PullRequestMutationAction) -> Void = { _ in }
    ) {
        self.entry = entry
        self.canMutate = canMutate
        self.isBusy = isBusy
        self.showSeparator = showSeparator
        self.onSelect = onSelect
        self.onRequestReview = onRequestReview
        self.onRequestMutation = onRequestMutation
    }

    private var checksIndicator: PullRequestIndicatorIcon? {
        PullRequestIndicatorResolver.checksIndicator(for: entry.checksState)
    }

    private var reviewIndicator: PullRequestIndicatorIcon? {
        PullRequestIndicatorResolver.reviewIndicator(
            decision: entry.reviewDecision,
            viewerReviewRequested: entry.viewerReviewRequested
        )
    }

    private var visibleLabels: [PullRequestLabelItem] {
        Array(entry.labels.prefix(2))
    }

    private var overflowLabelCount: Int {
        max(0, entry.labels.count - 2)
    }

    private var rowAccessibilityLabel: String {
        var parts: [String] = [
            "\(ForgeText.term(entry.changeRequestSingular).localizedCapitalized) \(entry.number)",
            entry.title,
            (entry.isDraft ? .draft : entry.state).localizedWord,
        ]
        if entry.state == .open && !entry.isDraft && entry.mergeability == .conflicting {
            parts.append(GoatL10n.sourceText("has conflicts"))
        }
        parts.append(entry.author.map { GoatL10n.sourceText("by \($0.login)") } ?? GoatL10n.sourceText("by unknown author"))
        if let review = reviewIndicator {
            parts.append(review.accessibilityLabel)
        }
        if let checks = checksIndicator {
            parts.append(checks.accessibilityLabel)
        }
        if let stack = entry.stack {
            parts.append(GoatL10n.sourceText("stack \(stack.position) of \(stack.total)"))
        }
        if !entry.labels.isEmpty {
            parts.append(entry.labels.map(\.name).joined(separator: ", "))
        }
        if entry.additions > 0 || entry.deletions > 0 {
            parts.append("+\(entry.additions) -\(entry.deletions)")
        }
        return parts.joined(separator: ", ")
    }

    public var body: some View {
        Button(action: onSelect) {
            HStack(alignment: .top, spacing: 12) {
                PullRequestStatusGlyphView(
                    state: entry.state,
                    isDraft: entry.isDraft,
                    mergeability: entry.mergeability,
                    size: 16
                )
                .padding(.top, 2)

                VStack(alignment: .leading, spacing: 4) {
                    metadataHeaderLine
                    titleLine
                    footerMetaLine
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isBusy)
        .opacity(isBusy ? 0.5 : 1.0)
        .overlay(alignment: .bottom) {
            if showSeparator {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, GoatTokens.Layout.screenHorizontalPadding + 32)
            }
        }
        .contextMenu {
            contextMenuItems
        }
        .accessibilityLabel(rowAccessibilityLabel)
        .accessibilityHint(GoatL10n.sourceText("Double tap to open. Touch and hold for quick actions."))
    }

    private var metadataHeaderLine: some View {
        HStack(spacing: 6) {
            PullRequestAvatarView(
                login: entry.author?.login,
                avatarUrl: entry.author?.avatarUrl,
                size: 16
            )
            HStack(spacing: 4) {
                Text(entry.repository)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(PullRequestNumberFormatting.numberTag(entry.number))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.iconMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }
            .layoutPriority(1)

            Spacer(minLength: 4)

            if let stack = entry.stack {
                HStack(spacing: 3) {
                    Image(systemName: "square.3.layers.3d")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text("\(stack.position)/\(stack.total)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .fixedSize(horizontal: true, vertical: false)
            }

            if entry.updatedAtMs > 0 {
                Text(PullRequestTimeFormatting.relativeLabel(fromMs: entry.updatedAtMs))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.iconMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
    }

    private var titleLine: some View {
        Text(entry.title)
            .font(GoatTokens.Typography.rowTitle)
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.leading)
            .lineLimit(2)
            .truncationMode(.tail)
    }

    private var footerMetaLine: some View {
        HStack(spacing: 6) {
            HStack(spacing: 4) {
                ForEach(visibleLabels) { label in
                    PullRequestLabelPillView(label: label, maxWidth: 160)
                }
                if overflowLabelCount > 0 {
                    Text("+\(overflowLabelCount)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.iconMuted.color)
                        .goatTabularDigits()
                        .fixedSize(horizontal: true, vertical: false)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if let checks = checksIndicator {
                Image(systemName: checks.symbolName)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(checks.color(in: palette))
                    .accessibilityLabel(checks.accessibilityLabel)
            }

            if let review = reviewIndicator {
                Image(systemName: review.symbolName)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(review.color(in: palette))
                    .accessibilityLabel(review.accessibilityLabel)
            }

            if entry.additions > 0 || entry.deletions > 0 {
                PullRequestDiffStatsView(
                    additions: entry.additions,
                    deletions: entry.deletions,
                    compact: true
                )
            }
        }
    }

    @ViewBuilder
    private var contextMenuItems: some View {
        Section(PullRequestNumberFormatting.targetSubtitle(number: entry.number, repository: entry.repository)) {
            Button {
                onSelect()
            } label: {
                Label(PullRequestListFormatting.openLabel(for: entry), systemImage: "arrow.up.right")
            }

            if canMutate && (entry.state == .open || entry.state == .draft) {
                Button {
                    onRequestReview()
                } label: {
                    Label(GoatL10n.sourceText("Request review"), systemImage: "person.badge.plus")
                }

                let isDraftState = entry.isDraft || entry.state == .draft
                Button {
                    onRequestMutation(isDraftState ? .ready : .draft)
                } label: {
                    Label(
                        isDraftState ? GoatL10n.sourceText("Mark ready for review") : GoatL10n.sourceText("Convert to draft"),
                        systemImage: "pencil"
                    )
                }

                Button(role: .destructive) {
                    onRequestMutation(.close)
                } label: {
                    Label(PullRequestListFormatting.closeLabel(for: entry), systemImage: "xmark")
                }
            } else if canMutate && entry.state == .closed {
                Button {
                    onRequestMutation(.reopen)
                } label: {
                    Label(PullRequestListFormatting.reopenLabel(for: entry), systemImage: "arrow.clockwise")
                }
            }
        }

        Divider()

        if let shareURL = URL(string: entry.url) {
            ShareLink(item: shareURL) {
                Label(GoatL10n.sourceText("Share…"), systemImage: "square.and.arrow.up")
            }
        }

        Button {
            PullRequestClipboardHelper.copy(entry.url)
        } label: {
            Label(GoatL10n.sourceText("Copy link"), systemImage: "link")
        }

        if let externalURL = URL(string: entry.url) {
            Button {
                openURL(externalURL)
            } label: {
                Label(PullRequestListFormatting.openOnProviderLabel(for: entry), systemImage: "safari")
            }
        }
    }
}

// MARK: - Expandable List Errors Banner (`PullRequestsScreen.tsx:62-83`)

public struct PullRequestListErrorsBannerView: View {
    @Environment(\.goatPalette) private var palette
    public let messages: [String]
    @State private var isExpanded = false

    public init(messages: [String]) {
        self.messages = messages
    }

    private var title: String {
        messages.count == 1
            ? GoatL10n.sourceText("1 error loading pull requests")
            : GoatL10n.sourceText("\(messages.count) errors loading pull requests")
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.warning.color)
                    Text(title)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(title)
            .accessibilityValue(isExpanded ? GoatL10n.sourceText("Expanded") : GoatL10n.sourceText("Collapsed"))

            if isExpanded {
                Text(messages.joined(separator: "\n"))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.bottom, 12)
            }

            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .background(palette.card.color)
    }
}
