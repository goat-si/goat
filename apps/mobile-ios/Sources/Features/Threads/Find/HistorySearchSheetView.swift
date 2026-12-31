import SwiftUI

/// Native 1:1 port of RN `HistorySearchSheet.tsx` (`Thread--find-search-history-sheet.png`):
/// left-aligned "Search history" header with plain close button, bordered "Search past messages" field,
/// capsule scope chips ("This thread" / "Subtree" / "All chats"), status notices, and scrollable hit rows.
public struct HistorySearchSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Bindable public var viewModel: HistorySearchViewModel
    public let onClose: () -> Void
    public let onOpenHit: (HistorySearchHit, String) -> Void

    @FocusState private var isQueryFocused: Bool

    public init(
        viewModel: HistorySearchViewModel,
        onClose: @escaping () -> Void,
        onOpenHit: @escaping (HistorySearchHit, String) -> Void
    ) {
        self.viewModel = viewModel
        self.onClose = onClose
        self.onOpenHit = onOpenHit
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            searchField
            scopeBar
            statusNotices
            resultsList
        }
        .padding(.horizontal, 16)
        .padding(.top, 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationDragIndicator(.hidden)
        .presentationCornerRadius(24)
        .onAppear {
            if viewModel.query.isEmpty {
                isQueryFocused = true
            }
            viewModel.startIfNeeded()
        }
        .onDisappear {
            viewModel.cancel()
        }
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var header: some View {
        HStack(spacing: 8) {
            Text(FindL10n.searchHistory(locale: effectiveLocale))
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.system(size: 17, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(FindL10n.close(locale: effectiveLocale))
        }
    }

    @ViewBuilder
    private var searchField: some View {
        let placeholder = FindL10n.searchPastMessages(locale: effectiveLocale)
        HStack(spacing: 8) {
            if staticRendering {
                Text(viewModel.query.isEmpty ? placeholder : viewModel.query)
                    .foregroundStyle(viewModel.query.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                TextField(
                    placeholder,
                    text: Binding(
                        get: { viewModel.query },
                        set: { viewModel.updateQuery($0) }
                    )
                )
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .focused($isQueryFocused)
                .autocorrectionDisabled(true)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .submitLabel(.search)
                #endif
                GoatSearchClearButton(text: Binding(get: { viewModel.query }, set: { viewModel.updateQuery($0) }), focus: $isQueryFocused)
            }
        }
        .font(.system(size: 16))
        .padding(.leading, 12)
        .padding(.trailing, staticRendering ? 12 : 4)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color.clear)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .accessibilityLabel(placeholder)
    }

    private var scopeBar: some View {
        let isKo = FindL10n.isKorean(effectiveLocale)
        return HStack(spacing: 8) {
            ForEach(HistorySearchScope.allCases) { scope in
                let selected = viewModel.scope == scope
                let label = scope.label(thisLabel: viewModel.thisLabel, locale: effectiveLocale)
                Button {
                    viewModel.selectScope(scope)
                } label: {
                    Text(label)
                        .font(.system(size: 14, weight: selected || isKo ? .semibold : .medium))
                        .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                        .lineLimit(1)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 34)
                        .background(
                            Capsule(style: .continuous)
                                .fill(selected ? palette.primary.color : palette.groupedCard.color)
                        )
                        .overlay(
                            Capsule(style: .continuous)
                                .strokeBorder(
                                    selected ? Color.clear : palette.border.color,
                                    lineWidth: GoatTokens.Layout.borderWidth
                                )
                        )
                        .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(label)
                .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
            }
            Spacer(minLength: 0)
        }
    }

    @ViewBuilder
    private var statusNotices: some View {
        if viewModel.localOnly && viewModel.status == .done {
            Text(FindL10n.searchedThisComputerOnly(locale: effectiveLocale))
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
        }
        if viewModel.status == .done { HistorySearchUnavailableHostsView(hosts: viewModel.unavailableHosts) }
        switch viewModel.status {
        case .idle:
            EmptyView()
        case .searching:
            Text(FindL10n.searching(locale: effectiveLocale))
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
        case .failed:
            Button {
                viewModel.retry()
            } label: {
                Text(FindL10n.searchHistoryFailed(locale: effectiveLocale))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        case .done where viewModel.hits.isEmpty:
            Text(FindL10n.noResults(locale: effectiveLocale))
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
        case .done:
            EmptyView()
        }
    }

    private var resultsList: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(Array(viewModel.hits.enumerated()), id: \.offset) { _, hit in
                    hitRow(hit)
                }
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func hitRow(_ hit: HistorySearchHit) -> some View {
        let timestamp = HistorySearchWire.formattedTimestamp(hit.messageCreatedAt)
        let sourceLabel = hit.source.displayLabel(locale: effectiveLocale)
        let meta = timestamp.map { "\(sourceLabel) · \($0)" } ?? sourceLabel
        return Button {
            onOpenHit(hit, viewModel.trimmedQuery)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                if viewModel.showsHitTitle {
                    Text(hit.hostName.map { "\(hit.title) · \($0)" } ?? hit.title)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                }
                Text(meta)
                    .font(.system(size: 12))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Text(InlineMarkScanner.strip(hit.snippet, isExcerpt: true))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(3)
                    .multilineTextAlignment(.leading)
            }
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }
}
