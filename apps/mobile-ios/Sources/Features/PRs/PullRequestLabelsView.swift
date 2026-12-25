import SwiftUI

/// Form sheet (0.75 detent) for toggling PR labels (`GoatRoute.pullRequestLabels`).
public struct PullRequestLabelsView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let target: GoatPullRequestTarget
    public let coordinator: PullRequestCoordinatorStore

    @State private var detail: PullRequestDetailRecord?
    @State private var candidates: [PullRequestLabelItem] = []
    @State private var query: String = ""
    @State private var isLoading = false
    @State private var loadError: String?
    @State private var actionError: String?
    @State private var pendingToggle: (name: String, applied: Bool)?
    @State private var isTruncated = false

    public init(
        target: GoatPullRequestTarget,
        coordinator: PullRequestCoordinatorStore,
        initialDetail: PullRequestDetailRecord? = nil,
        initialCandidates: [PullRequestLabelItem] = []
    ) {
        self.target = target
        self.coordinator = coordinator
        self._detail = State(initialValue: initialDetail)
        self._candidates = State(initialValue: initialCandidates)
    }

    private var isAllowed: Bool {
        guard let detail else { return false }
        return detail.isConnected
            && detail.capabilities.canWrite
            && detail.entry.canWrite
            && detail.capabilities.labels
    }

    private var readOnlyReason: String? {
        guard let detail, !isAllowed else { return nil }
        if !detail.isConnected { return GoatL10n.sourceText("Reconnect to change labels.") }
        if !detail.capabilities.canWrite || !detail.entry.canWrite {
            return GoatL10n.sourceText("This device isn't allowed to change source control on this environment.")
        }
        if !detail.capabilities.labels {
            return GoatL10n.sourceText("This provider doesn't support changing labels.")
        }
        return GoatL10n.sourceText("Changing labels needs triage access on this repository.")
    }

    /// Host order preserved so toggling never jumps a row out from under the user's tap.
    private var filteredCandidates: [PullRequestLabelItem] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return candidates }
        return candidates.filter { item in
            item.name.lowercased().contains(needle)
                || (item.description?.lowercased().contains(needle) ?? false)
        }
    }

    public var body: some View {
        VStack(spacing: 0) {
            contentBody
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(localized("Labels"))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .searchable(text: $query, prompt: localized("Search labels"))
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(localized("Labels"))
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(PullRequestNumberFormatting.targetSubtitle(number: target.number, repository: target.repository))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .goatTabularDigits()
                }
            }
            ToolbarItem(placement: .cancellationAction) {
                Button { closeSheet() } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                }
                .accessibilityLabel(localized("Close labels"))
            }
        }
        .presentationDetents([.fraction(0.75), .large])
        .task(id: target.storageKey) {
            if candidates.isEmpty || detail == nil {
                await load()
            }
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        if isLoading && candidates.isEmpty {
            GoatLoadingSkeletonView(label: localized("Loading labels…"), rowCount: 4)
        } else if let loadError, candidates.isEmpty {
            GoatErrorStateView(
                title: GoatL10n.sourceText("Couldn't load labels"),
                message: loadError,
                onRetry: { Task { await load() } }
            )
        } else {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let reason = readOnlyReason {
                        Text(reason)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if let actionError {
                        Text(actionError)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    if filteredCandidates.isEmpty {
                        GoatEmptyStateView(
                            symbolName: "tag",
                            title: query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                ? localized("No labels available")
                                : localized("No matching labels"),
                            subtitle: query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                ? localized("This repository has no labels yet.")
                                : localized("Try a different search term.")
                        )
                    } else {
                        VStack(spacing: 0) {
                            ForEach(Array(filteredCandidates.enumerated()), id: \.element.id) { index, item in
                                if index > 0 {
                                    Rectangle()
                                        .fill(palette.hairlineColor)
                                        .frame(height: GoatTokens.Layout.hairlineWidth)
                                }
                                labelRow(item)
                            }
                        }
                        .goatCardStyle(palette)
                    }

                    if isTruncated {
                        Text(localized("More labels exist on the provider than were returned."))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
        }
    }

    private func labelRow(_ item: PullRequestLabelItem) -> some View {
        let isPendingThis = pendingToggle?.name == item.name
        let isSelected = (isPendingThis ? pendingToggle?.applied : nil) ?? item.isApplied
        let dotColor = PullRequestColorHelper.color(hex: item.color, fallback: palette.iconMuted.color)

        return Button {
            Task { await toggle(item) }
        } label: {
            HStack(spacing: 12) {
                Circle()
                    .fill(dotColor)
                    .frame(width: 10, height: 10)
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.name)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    if let description = item.description, !description.isEmpty {
                        Text(description)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                if isPendingThis {
                    ProgressView().tint(palette.primary.color)
                } else {
                    Image(systemName: isSelected ? "checkmark.square.fill" : "square")
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(isSelected ? palette.primary.color : palette.iconMuted.color)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .padding(.vertical, 12)
            .frame(minHeight: 54)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!isAllowed || pendingToggle != nil)
        .accessibilityLabel(isSelected ? localized("\(item.name), selected") : localized("\(item.name), not selected"))
    }

    private func load() async {
        isLoading = true
        loadError = nil
        defer { isLoading = false }
        let client = coordinator.client
        let target = self.target
        async let detailTask = client.loadPullRequestDetailV2(target: target)
        async let labelsTask = client.loadPullRequestLabelCandidates(target: target)
        do {
            let loadedDetail = try await detailTask
            let loadedLabels = try await labelsTask
            detail = loadedDetail
            candidates = loadedLabels.labels
            isTruncated = loadedLabels.truncated
        } catch {
            loadError = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't load labels for this pull request."))
        }
    }

    private func toggle(_ item: PullRequestLabelItem) async {
        guard isAllowed, pendingToggle == nil else { return }
        let nextApplied = !item.isApplied
        pendingToggle = (name: item.name, applied: nextApplied)
        actionError = nil
        do {
            let updatedApplied = try await coordinator.client.setPullRequestLabels(
                target: target,
                labels: [item.name],
                applied: nextApplied
            )
            candidates = Self.reconciledCandidates(
                current: candidates,
                toggledName: item.name,
                nextApplied: nextApplied,
                returnedApplied: updatedApplied
            )
            coordinator.bumpRefresh(for: target)
        } catch {
            actionError = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't update this label. Try again."))
        }
        pendingToggle = nil
    }

    /// Reconciles local label candidates with the host's applied label set without wiping sibling
    /// applied labels if a response omits `labels` or returns an empty payload (`P1-21`).
    static func reconciledCandidates(
        current: [PullRequestLabelItem],
        toggledName: String,
        nextApplied: Bool,
        returnedApplied: [PullRequestLabelItem]
    ) -> [PullRequestLabelItem] {
        let appliedNames = Set(returnedApplied.map(\.name))
        let missingAddedToggle = nextApplied && !appliedNames.contains(toggledName)
        let emptyRemovalWithSiblings = !nextApplied
            && returnedApplied.isEmpty
            && current.contains(where: { $0.isApplied && $0.name != toggledName })
        if missingAddedToggle || emptyRemovalWithSiblings {
            return current.map { entry in
                PullRequestLabelItem(
                    name: entry.name,
                    color: entry.color,
                    description: entry.description,
                    isApplied: entry.name == toggledName ? nextApplied : entry.isApplied
                )
            }
        }
        return current.map { entry in
            PullRequestLabelItem(
                name: entry.name,
                color: entry.color,
                description: entry.description,
                isApplied: appliedNames.contains(entry.name)
            )
        }
    }

    private func closeSheet() {
        if let navigator, !navigator.presentations.isEmpty {
            navigator.dismissPresentation()
        } else {
            dismiss()
        }
    }

    private static func formatError(_ error: any Error, fallback: String) -> String {
        PullRequestErrorText.message(error, fallback: fallback)
    }
}

/// Non-ScrollView labels sheet content for `ImageRenderer` headless snapshots.
public struct PullRequestLabelsContentView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    public let number: Int
    public let repository: String
    public let candidates: [PullRequestLabelItem]
    public let readOnlyReason: String?

    public init(
        number: Int,
        repository: String,
        candidates: [PullRequestLabelItem],
        readOnlyReason: String? = nil
    ) {
        self.number = number
        self.repository = repository
        self.candidates = candidates
        self.readOnlyReason = readOnlyReason
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            VStack(alignment: .leading, spacing: 2) {
                Text(localized("Labels")).font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                Text(PullRequestNumberFormatting.targetSubtitle(number: number, repository: repository)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }
            if let readOnlyReason, !readOnlyReason.isEmpty {
                Text(readOnlyReason).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            VStack(spacing: 0) {
                ForEach(Array(candidates.enumerated()), id: \.element.id) { index, item in
                    if index > 0 { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
                    HStack(spacing: 12) {
                        Circle()
                            .fill(PullRequestColorHelper.color(hex: item.color, fallback: palette.iconMuted.color))
                            .frame(width: 10, height: 10)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.name).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color).lineLimit(1)
                            if let description = item.description, !description.isEmpty {
                                Text(description).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(2)
                            }
                        }
                        Spacer(minLength: 8)
                        Image(systemName: item.isApplied ? "checkmark.square.fill" : "square")
                            .font(.system(size: 18, weight: .medium))
                            .foregroundStyle(item.isApplied ? palette.primary.color : palette.iconMuted.color)
                    }
                    .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.vertical, 12).frame(minHeight: 54)
                }
            }
            .goatCardStyle(palette)
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding).frame(maxWidth: .infinity, alignment: .leading).background(palette.sheet.color)
    }
}
