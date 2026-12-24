import SwiftUI

/// Non-ScrollView content body for `PullRequestFilterSearchView` so `ImageRenderer` snapshot tests
/// can render label and author search pickers cleanly in Light and Dark modes.
public struct PullRequestFilterSearchContentView: View {
    @Environment(\.goatPalette) private var palette
    public let kind: GoatPullRequestFilterSearchParams.Kind
    public let choices: [String]
    public let selectedValues: [String]
    public let labelColorsByLowercasedName: [String: String]
    public let isLoading: Bool
    public let hasError: Bool
    @Binding public var query: String
    public let onSelect: (String) -> Void

    public init(
        kind: GoatPullRequestFilterSearchParams.Kind,
        choices: [String],
        selectedValues: [String],
        labelColorsByLowercasedName: [String: String],
        isLoading: Bool,
        hasError: Bool,
        query: Binding<String>,
        onSelect: @escaping (String) -> Void
    ) {
        self.kind = kind
        self.choices = choices
        self.selectedValues = selectedValues
        self.labelColorsByLowercasedName = labelColorsByLowercasedName
        self.isLoading = isLoading
        self.hasError = hasError
        self._query = query
        self.onSelect = onSelect
    }

    private func isSelected(_ value: String) -> Bool {
        selectedValues.contains { $0.caseInsensitiveCompare(value) == .orderedSame }
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if kind == .labels && selectedValues.count >= PullRequestPreferencesStore.maxSelectedLabels {
                Text(GoatL10n.sourceText("Up to \(PullRequestPreferencesStore.maxSelectedLabels) labels can be selected at once."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            }

            if choices.isEmpty {
                emptyOrLoadingState
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(choices.enumerated()), id: \.element) { index, value in
                        if index > 0 {
                            Rectangle()
                                .fill(palette.hairlineColor)
                                .frame(height: GoatTokens.Layout.hairlineWidth)
                                .padding(.leading, GoatTokens.Layout.cardPadding)
                        }
                        choiceRow(value: value, selected: isSelected(value))
                    }
                }
                .goatCardStyle(palette)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            }
        }
        .padding(.bottom, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.screen.color)
    }

    private func choiceRow(value: String, selected: Bool) -> some View {
        let hexColor = labelColorsByLowercasedName[value.lowercased()]
        let labelLimitReached = kind == .labels
            && !selected
            && selectedValues.count >= PullRequestPreferencesStore.maxSelectedLabels

        return Button {
            onSelect(value)
        } label: {
            HStack(spacing: 10) {
                if kind == .labels {
                    PullRequestLabelPillView(
                        label: PullRequestLabelItem(name: value, color: hexColor, isApplied: selected),
                        maxWidth: 240
                    )
                } else {
                    PullRequestAvatarView(login: value, size: 22)
                    Text(value)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                }

                Spacer(minLength: 8)

                if selected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.primary.color)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .frame(minHeight: 52)
            .background(selected ? palette.rowSelected.color.opacity(0.45) : Color.clear)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(labelLimitReached)
        .opacity(labelLimitReached ? 0.5 : 1.0)
        .accessibilityLabel(value)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    @ViewBuilder
    private var emptyOrLoadingState: some View {
        if isLoading {
            HStack {
                Spacer()
                ProgressView()
                    .tint(palette.primary.color)
                Spacer()
            }
            .padding(.vertical, 32)
        } else if hasError {
            GoatEmptyStateView(
                symbolName: "exclamationmark.triangle",
                title: GoatL10n.sourceText("Couldn't search the host"),
                subtitle: GoatL10n.sourceText("The host didn't answer. Try again in a moment.")
            )
            .padding(.vertical, 16)
        } else {
            let title = kind == .labels ? GoatL10n.sourceText("No matching labels") : GoatL10n.sourceText("No matching authors")
            let subtitle = kind == .labels
                ? GoatL10n.sourceText("Search the labels of the repositories this list covers.")
                : GoatL10n.sourceText("Search people by name or handle on the repositories' hosts.")
            GoatEmptyStateView(
                symbolName: "magnifyingglass",
                title: title,
                subtitle: subtitle
            )
            .padding(.vertical, 16)
        }
    }
}

/// RN `PullRequestFilterSearchScreen.tsx` for `.pullRequestFilterSearch`.
public struct PullRequestFilterSearchView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let params: GoatPullRequestFilterSearchParams
    public let coordinator: PullRequestCoordinatorStore
    public let onDismiss: (() -> Void)?

    @State private var query: String = ""
    @State private var settledQuery: String = ""
    @State private var hostedValues: [String] = []
    @State private var seenLabelColors: [String: String] = [:]
    @State private var isLoadingHosted: Bool = false
    @State private var hasSearchError: Bool = false

    public init(
        params: GoatPullRequestFilterSearchParams,
        coordinator: PullRequestCoordinatorStore,
        onDismiss: (() -> Void)? = nil
    ) {
        self.params = params
        self.coordinator = coordinator
        self.onDismiss = onDismiss
    }

    private var controls: PullRequestListControls {
        coordinator.preferences.filtersDocument.controls(for: params.environmentId)
    }

    private var selectedLabels: [String] {
        controls.filters.selectedLabels
    }

    private var selectedValues: [String] {
        switch params.kind {
        case .labels:
            return selectedLabels
        case .authors:
            if let author = controls.filters.author, !author.isEmpty {
                return [author]
            }
            return []
        case .references:
            return []
        }
    }

    private var mergedLabelColors: [String: String] {
        var merged = seenLabelColors
        for (key, value) in params.labelColors {
            merged[key.lowercased()] = value
        }
        return merged
    }

    private var trimmedQuery: String {
        String(query.trimmingCharacters(in: .whitespacesAndNewlines).prefix(100))
    }

    private var isSettled: Bool {
        settledQuery == trimmedQuery
    }

    private var choices: [String] {
        PullRequestFilterRules.filterChoices(
            selected: selectedValues,
            loaded: params.suggestions,
            hosted: isSettled ? hostedValues : [],
            query: query
        )
    }

    private var screenTitle: String {
        switch params.kind {
        case .labels: return GoatL10n.sourceText("Filter by label")
        case .authors: return GoatL10n.sourceText("Filter by author")
        case .references: return GoatL10n.sourceText("Filter by reference")
        }
    }

    private var closeAccessibilityLabel: String {
        switch params.kind {
        case .labels: return GoatL10n.sourceText("Close label filter")
        case .authors: return GoatL10n.sourceText("Close author filter")
        case .references: return GoatL10n.sourceText("Close filter")
        }
    }

    private var searchPlaceholder: String {
        switch params.kind {
        case .labels: return GoatL10n.sourceText("Search labels")
        case .authors: return GoatL10n.sourceText("Search authors")
        case .references: return GoatL10n.sourceText("Search references")
        }
    }

    public var body: some View {
        ScrollView {
            PullRequestFilterSearchContentView(
                kind: params.kind,
                choices: choices,
                selectedValues: selectedValues,
                labelColorsByLowercasedName: mergedLabelColors,
                isLoading: isLoadingHosted || !isSettled,
                hasError: hasSearchError,
                query: $query,
                onSelect: handleChoose
            )
            .padding(.top, 8)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(screenTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .searchable(text: $query, prompt: searchPlaceholder)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    closeScreen()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                }
                .accessibilityLabel(closeAccessibilityLabel)
            }
        }
        .task(id: trimmedQuery) {
            await performDebouncedSearch(for: trimmedQuery)
        }
    }

    private func performDebouncedSearch(for targetQuery: String) async {
        hasSearchError = false
        if !targetQuery.isEmpty {
            do {
                try await Task.sleep(for: .milliseconds(250))
            } catch {
                return
            }
        }
        guard !Task.isCancelled else { return }

        settledQuery = targetQuery
        isLoadingHosted = true
        defer { isLoadingHosted = false }

        let request = PullRequestFilterOptionsRequest(
            kind: params.kind,
            environmentIds: params.environmentIds,
            projectId: controls.projectId,
            includeUpstream: controls.includeUpstream,
            query: targetQuery
        )
        do {
            let result = try await coordinator.client.searchPullRequestFilterOptions(request: request)
            guard !Task.isCancelled else { return }
            hostedValues = result.items.map(\.value)
            if params.kind == .labels {
                for item in result.items {
                    if let color = item.color, !color.isEmpty {
                        seenLabelColors[item.value.lowercased()] = color
                    }
                }
            }
            hasSearchError = false
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled else { return }
            hostedValues = []
            hasSearchError = true
        }
    }

    private func handleChoose(_ value: String) {
        if params.kind == .authors {
            let alreadySelected = selectedValues.contains {
                $0.caseInsensitiveCompare(value) == .orderedSame
            }
            coordinator.preferences.updateControls(for: params.environmentId) { next in
                next.filters.author = alreadySelected ? nil : value
            }
            coordinator.bumpListRefresh()
            closeScreen()
            return
        }

        if params.kind == .labels {
            coordinator.preferences.updateControls(for: params.environmentId) { next in
                var current = next.filters.selectedLabels
                if let idx = current.firstIndex(where: { $0.caseInsensitiveCompare(value) == .orderedSame }) {
                    current.remove(at: idx)
                } else if current.count < PullRequestPreferencesStore.maxSelectedLabels {
                    current.append(value)
                }
                next.filters.labels = current.map { [$0] }
            }
            coordinator.bumpListRefresh()
        }
    }

    private func closeScreen() {
        if let onDismiss {
            onDismiss()
        } else if let navigator {
            navigator.goBack()
        } else {
            dismiss()
        }
    }
}
