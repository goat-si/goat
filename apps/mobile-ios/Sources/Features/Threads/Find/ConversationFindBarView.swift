import SwiftUI

/// Recessed Precision in-thread Conversation Find bar matching RN `ConversationFindBar.tsx`.
///
/// Design invariants (`DESIGN.md` §1.3 `PHIL-01..06`, §10.2):
/// - Flat opaque `16pt` raised card (`palette.card`, `1pt` `palette.border` rim), zero nested boxes.
/// - Plain `.textFieldStyle(.plain)` query field, `3/12` tabular match counter,
///   previous/next/close controls all meeting the `>= 44x44pt` touch floor (RN has no clear button).
/// - Focuses the field when shown and on every `openGeneration` change; auto-reveals once per settled query.
public struct ConversationFindBarView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable public var viewModel: ConversationFindViewModel
    @FocusState private var isQueryFocused: Bool
    /// The query's selection; the whole query is selected when the field takes focus (P18B-08).
    @State private var querySelection: TextSelection?

    public let placeholder: String
    public let olderHistory: ConversationFindOlderHistory?
    public let onReveal: ((ConversationFindMatch) -> Void)?
    public let onLoadOlder: (() -> Void)?
    public let onSearchHistory: ((String) -> Void)?
    public let onClose: (() -> Void)?

    public init(
        viewModel: ConversationFindViewModel,
        placeholder: String? = nil,
        olderHistory: ConversationFindOlderHistory? = nil,
        onReveal: ((ConversationFindMatch) -> Void)? = nil,
        onLoadOlder: (() -> Void)? = nil,
        onSearchHistory: ((String) -> Void)? = nil,
        onClose: (() -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.placeholder = placeholder ?? ""
        self.olderHistory = olderHistory
        self.onReveal = onReveal
        self.onLoadOlder = onLoadOlder
        self.onSearchHistory = onSearchHistory
        self.onClose = onClose
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let resolvedPlaceholder = placeholder.isEmpty ? FindL10n.findInConversation(locale: effectiveLocale) : placeholder
        let hasMatches = !viewModel.matches.isEmpty
        let hasOlder = olderHistory?.hasMore == true
        // RN shows the second row only for a query or Search history (`ConversationFindBar.tsx:196`).
        let showsSecondaryRow = viewModel.hasQuery || onSearchHistory != nil

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 2) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .padding(.leading, 10)
                    .padding(.trailing, 4)

                TextField(resolvedPlaceholder, text: $viewModel.query, selection: $querySelection)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .textFieldStyle(.plain)
                    .focused($isQueryFocused)
                    .autocorrectionDisabled(true)
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    .submitLabel(.search)
                    #endif
                    .onSubmit {
                        if let match = viewModel.stepPrevious() {
                            onReveal?(match)
                        }
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .accessibilityLabel(resolvedPlaceholder)

                if !viewModel.compactCounterLabel.isEmpty {
                    Text(viewModel.compactCounterLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                        .fixedSize(horizontal: true, vertical: false)
                        .padding(.horizontal, 4)
                        .accessibilityLabel(
                            hasMatches
                                ? FindL10n.matchOf(index: viewModel.activeIndex + 1, total: viewModel.matches.count, locale: effectiveLocale)
                                : FindL10n.noMatches(locale: effectiveLocale)
                        )
                }

                barIconButton(
                    symbol: "chevron.up",
                    symbolSize: 16,
                    color: palette.icon.color,
                    accessibilityLabel: FindL10n.previousMatch(locale: effectiveLocale),
                    isDisabled: !hasMatches
                ) {
                    if let match = viewModel.stepPrevious() {
                        onReveal?(match)
                    }
                }

                barIconButton(
                    symbol: "chevron.down",
                    symbolSize: 16,
                    color: palette.icon.color,
                    accessibilityLabel: FindL10n.nextMatch(locale: effectiveLocale),
                    isDisabled: !hasMatches
                ) {
                    if let match = viewModel.stepNext() {
                        onReveal?(match)
                    }
                }

                barIconButton(
                    symbol: "xmark",
                    symbolSize: 16,
                    color: palette.icon.color,
                    accessibilityLabel: FindL10n.closeFind(locale: effectiveLocale)
                ) {
                    viewModel.close()
                    onClose?()
                }
            }
            .padding(.trailing, 4)

            if showsSecondaryRow {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.horizontal, 10)

                HStack(spacing: 8) {
                    excerptOrStatusView(locale: effectiveLocale)
                        .frame(maxWidth: .infinity, alignment: .leading)

                    if hasOlder, let onLoadOlder {
                        let loading = olderHistory?.isLoading == true
                        Button(action: onLoadOlder) {
                            Text(loading ? FindL10n.loading(locale: effectiveLocale) : FindL10n.loadOlder(locale: effectiveLocale))
                                .font(GoatTokens.Typography.caption)
                                .fontWeight(.semibold)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .fixedSize(horizontal: true, vertical: false)
                                .padding(.horizontal, 4)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(loading)
                        .opacity(loading ? 0.45 : 1.0)
                    }

                    if let onSearchHistory {
                        Button {
                            onSearchHistory(viewModel.query.trimmingCharacters(in: .whitespacesAndNewlines))
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "clock.arrow.circlepath")
                                    .font(.system(size: 13, weight: .medium))
                                Text(FindL10n.searchHistory(locale: effectiveLocale))
                                    .font(GoatTokens.Typography.caption)
                                    .fontWeight(.semibold)
                                    .lineLimit(1)
                            }
                            .fixedSize(horizontal: true, vertical: false)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 4)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(FindL10n.searchHistory(locale: effectiveLocale))
                    }
                }
                .padding(.horizontal, 12)
            }
        }
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        // RN focuses the field when the bar mounts (`ConversationFindBar.tsx:161` autoFocus) and again on every open
        // (`:120-123`), so the first open types at once and the field is in the accessibility tree (P17D-02).
        .onChange(of: viewModel.openGeneration, initial: true) { _, _ in
            isQueryFocused = true
        }
        // RN `selectTextOnFocus` (`ConversationFindBar.tsx:162`): taking focus selects the query, so reopening Find over
        // a previous query lets the next keystroke replace it.
        .onChange(of: isQueryFocused) { _, focused in
            guard focused, !viewModel.query.isEmpty else { return }
            querySelection = TextSelection(range: viewModel.query.startIndex..<viewModel.query.endIndex)
        }
        .task(id: "\(viewModel.query)#\(viewModel.matches.count)") {
            guard viewModel.hasQuery else { return }
            try? await Task.sleep(nanoseconds: 120_000_000)
            guard !Task.isCancelled else { return }
            if let match = viewModel.consumeAutoRevealIfNeeded() {
                onReveal?(match)
            }
        }
    }

    @ViewBuilder
    private func excerptOrStatusView(locale effectiveLocale: Locale) -> some View {
        let hasOlder = olderHistory?.hasMore == true
        if let excerpt = viewModel.activeExcerpt {
            Text(
                "\(Text(excerpt.before).foregroundStyle(palette.foregroundMuted.color))\(Text(excerpt.match).fontWeight(.semibold).foregroundStyle(palette.foreground.color))\(Text(excerpt.after).foregroundStyle(palette.foregroundMuted.color))"
            )
            .font(GoatTokens.Typography.caption)
            .lineLimit(1)
        } else if let status = viewModel.statusMessage(hasOlderHistory: hasOlder, locale: effectiveLocale) {
            Text(status)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        } else if hasOlder {
            Text(FindL10n.searchingLoadedMessages(locale: effectiveLocale))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        }
    }

    private func barIconButton(
        symbol: String,
        symbolSize: CGFloat,
        color: Color,
        accessibilityLabel: String,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: symbolSize, weight: .medium))
                .foregroundStyle(color)
                .goatMinTouchTarget()
                .opacity(isDisabled ? 0.38 : 1.0)
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .fixedSize()
        .accessibilityLabel(accessibilityLabel)
    }
}
