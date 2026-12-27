import SwiftUI

/// Form sheet (0.75 detent) for requesting or removing PR reviewers (`GoatRoute.pullRequestReviewers`).
public struct PullRequestReviewersView: View {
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
    @State private var candidates: [PullRequestReviewerEntry] = []
    @State private var query: String = ""
    @State private var manualLogin: String = ""
    @State private var isLoading = false
    @State private var isSearching = false
    @State private var pendingReviewerID: String?
    @State private var isManualBusy = false
    @State private var loadError: String?
    @State private var feedbackMessage: String?
    @State private var feedbackIsError = false
    @State private var isTruncated = false

    public init(
        target: GoatPullRequestTarget,
        coordinator: PullRequestCoordinatorStore,
        initialDetail: PullRequestDetailRecord? = nil,
        initialCandidates: [PullRequestReviewerEntry] = []
    ) {
        self.target = target
        self.coordinator = coordinator
        self._detail = State(initialValue: initialDetail)
        self._candidates = State(initialValue: initialCandidates)
    }

    private var listCandidatesEnabled: Bool {
        detail?.capabilities.listReviewerCandidates ?? true
    }

    private var searchCandidatesEnabled: Bool {
        detail?.capabilities.searchReviewerCandidates ?? false
    }

    private var isAllowed: Bool {
        guard let detail else { return false }
        let isOpen = detail.entry.state == .open || detail.entry.state == .draft
        return detail.isConnected
            && detail.capabilities.canWrite
            && detail.entry.canWrite
            && isOpen
            && detail.capabilities.requestReviewers
    }

    private var readOnlyReason: String? {
        guard let detail, !isAllowed else { return nil }
        if !detail.isConnected { return GoatL10n.sourceText("Reconnect to request reviewers.") }
        if !detail.capabilities.canWrite || !detail.entry.canWrite {
            return GoatL10n.sourceText("This device isn't allowed to change source control on this environment.")
        }
        if detail.entry.state != .open && detail.entry.state != .draft {
            return switch detail.entry.changeRequestSingular {
            case "pull request": GoatL10n.sourceText("Reviewers can only be requested on open pull requests.")
            case "merge request": GoatL10n.sourceText("Reviewers can only be requested on open merge requests.")
            default: "Reviewers can only be requested on open \(detail.entry.changeRequestSingular)s."
            }
        }
        return GoatL10n.sourceText("This provider doesn't support requesting reviewers.")
    }

    /// Requested reviewers appear first, followed by remaining candidates in alphabetical order.
    private var sortedCandidates: [PullRequestReviewerEntry] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = candidates.filter { item in
            needle.isEmpty
                || item.login.lowercased().contains(needle)
                || (item.name?.lowercased().contains(needle) ?? false)
        }
        return filtered.sorted { lhs, rhs in
            if lhs.isRequested != rhs.isRequested { return lhs.isRequested }
            return lhs.login.localizedCaseInsensitiveCompare(rhs.login) == .orderedAscending
        }
    }

    public var body: some View {
        VStack(spacing: 0) {
            contentBody
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(localized("Request review"))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .modifier(ConditionalSearchableModifier(enabled: listCandidatesEnabled, text: $query, prompt: localized("Search reviewers")))
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(localized("Request review"))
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
                .accessibilityLabel(localized("Close reviewers"))
            }
        }
        .presentationDetents([.fraction(0.75), .large])
        .task(id: target.storageKey) {
            if detail == nil || (listCandidatesEnabled && candidates.isEmpty) {
                await loadInitial()
            }
        }
        .task(id: query) {
            await performDebouncedSearch()
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        if isLoading && detail == nil {
            GoatLoadingSkeletonView(label: localized("Loading reviewers…"), rowCount: 4)
        } else if let loadError, detail == nil {
            GoatErrorStateView(
                title: GoatL10n.sourceText("Couldn't load reviewers"),
                message: loadError,
                onRetry: { Task { await loadInitial() } }
            )
        } else if listCandidatesEnabled {
            candidateListBody
        } else {
            manualEntryBody
        }
    }

    // MARK: - Mode A: Candidate List

    private var candidateListBody: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                statusMessages
                if isSearching {
                    HStack(spacing: 8) {
                        ProgressView().tint(palette.primary.color)
                        Text(localized("Searching reviewers…"))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }

                if sortedCandidates.isEmpty {
                    GoatEmptyStateView(
                        symbolName: "person.2",
                        title: query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? localized("No reviewer candidates")
                            : localized("No matching reviewers"),
                        subtitle: query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? localized("No suggested reviewers were returned for this repository.")
                            : localized("Try searching by another username or team.")
                    )
                } else {
                    VStack(spacing: 0) {
                        ForEach(Array(sortedCandidates.enumerated()), id: \.element.id) { index, candidate in
                            if index > 0 {
                                Rectangle()
                                    .fill(palette.hairlineColor)
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                            }
                            reviewerRow(candidate)
                        }
                    }
                    .goatCardStyle(palette)
                }

                if isTruncated {
                    Text(
                        searchCandidatesEnabled
                            ? localized("The provider has more reviewers than are listed here. Search to find them.")
                            : localized("The provider has more reviewers than it returned. Find additional reviewers on the provider.")
                    )
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    private func reviewerRow(_ candidate: PullRequestReviewerEntry) -> some View {
        let isPending = pendingReviewerID == candidate.id
        return Button {
            Task { await toggleCandidate(candidate) }
        } label: {
            HStack(spacing: 12) {
                PullRequestAvatarView(
                    login: candidate.login,
                    avatarUrl: candidate.avatarUrl,
                    size: 32
                )
                VStack(alignment: .leading, spacing: 2) {
                    Text(candidate.name ?? candidate.login)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(candidate.isTeam ? localized("\(candidate.login) · Team") : candidate.login)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                if isPending {
                    ProgressView().tint(palette.primary.color)
                } else if candidate.isRequested {
                    HStack(spacing: 5) {
                        Text(localized("Requested"))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Image(systemName: "checkmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.icon.color)
                    }
                } else {
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .padding(.vertical, 10)
            .frame(minHeight: 58)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!isAllowed || pendingReviewerID != nil)
    }

    // MARK: - Mode B: Manual Reviewer Login/ID

    private var manualEntryBody: some View {
        let trimmed = manualLogin.trimmingCharacters(in: .whitespacesAndNewlines)
        return ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                statusMessages
                Text(localized("Enter a reviewer username or identifier."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)

                TextField(localized("Reviewer login or ID"), text: $manualLogin)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .textFieldStyle(.plain)
                    .tint(palette.focus.color)
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    #endif
                    .autocorrectionDisabled()
                    .padding(12)
                    .goatCardStyle(palette)

                GoatPrimaryButton(
                    isManualBusy ? localized("Submitting…") : localized("Request review"),
                    systemImage: "person.badge.plus",
                    isFullWidth: true,
                    isDisabled: !isAllowed || trimmed.isEmpty || isManualBusy
                ) {
                    Task { await submitManual(login: trimmed, requested: true) }
                }

                GoatSecondaryButton(
                    localized("Remove review request"),
                    systemImage: "person.badge.minus",
                    isDestructive: true,
                    isFullWidth: true,
                    isDisabled: !isAllowed || trimmed.isEmpty || isManualBusy
                ) {
                    Task { await submitManual(login: trimmed, requested: false) }
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    @ViewBuilder
    private var statusMessages: some View {
        if let reason = readOnlyReason {
            Text(reason)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        if let feedbackMessage {
            Text(feedbackMessage)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(feedbackIsError ? palette.danger.color : palette.statusOnline.color)
        }
    }

    // MARK: - Actions

    private func loadInitial() async {
        isLoading = true
        loadError = nil
        defer { isLoading = false }
        do {
            let loadedDetail = try await coordinator.client.loadPullRequestDetailV2(target: target)
            detail = loadedDetail
            if loadedDetail.capabilities.listReviewerCandidates {
                let result = try await coordinator.client.loadPullRequestReviewerCandidates(
                    target: target,
                    query: nil
                )
                candidates = result.reviewers
                isTruncated = result.truncated
            }
        } catch {
            loadError = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't load reviewers."))
        }
    }

    private func performDebouncedSearch() async {
        guard listCandidatesEnabled, searchCandidatesEnabled else { return }
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            isSearching = true
            let result = try await coordinator.client.loadPullRequestReviewerCandidates(
                target: target,
                query: trimmed.isEmpty ? nil : trimmed
            )
            guard !Task.isCancelled else { return }
            candidates = result.reviewers
            isTruncated = result.truncated
        } catch is CancellationError {
            return
        } catch {
            feedbackMessage = Self.formatError(error, fallback: GoatL10n.sourceText("Provider reviewer search failed."))
            feedbackIsError = true
        }
        isSearching = false
    }

    private func toggleCandidate(_ candidate: PullRequestReviewerEntry) async {
        guard isAllowed, pendingReviewerID == nil else { return }
        pendingReviewerID = candidate.id
        feedbackMessage = nil
        let nextRequested = !candidate.isRequested
        do {
            try await coordinator.client.requestPullRequestReviewers(
                target: target,
                reviewers: [PullRequestReviewerInput(id: candidate.id, isTeam: candidate.isTeam)],
                requested: nextRequested
            )
            candidates = candidates.map { entry in
                guard entry.id == candidate.id else { return entry }
                return PullRequestReviewerEntry(
                    id: entry.id,
                    login: entry.login,
                    name: entry.name,
                    avatarUrl: entry.avatarUrl,
                    isTeam: entry.isTeam,
                    reviewState: entry.reviewState,
                    isOutdated: entry.isOutdated,
                    isRequested: nextRequested
                )
            }
            coordinator.bumpRefresh(for: target)
        } catch {
            feedbackMessage = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't update review request."))
            feedbackIsError = true
        }
        pendingReviewerID = nil
    }

    private func submitManual(login: String, requested: Bool) async {
        guard isAllowed, !isManualBusy else { return }
        isManualBusy = true
        feedbackMessage = nil
        defer { isManualBusy = false }
        do {
            try await coordinator.client.requestPullRequestReviewers(
                target: target,
                reviewers: [PullRequestReviewerInput(id: login, isTeam: false)],
                requested: requested
            )
            coordinator.bumpRefresh(for: target)
            feedbackMessage = requested
                ? localized("Requested review from \(login).")
                : localized("Removed review request for \(login).")
            feedbackIsError = false
            manualLogin = ""
        } catch {
            feedbackMessage = Self.formatError(error, fallback: GoatL10n.sourceText("Couldn't update review request."))
            feedbackIsError = true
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

private struct ConditionalSearchableModifier: ViewModifier {
    let enabled: Bool
    @Binding var text: String
    let prompt: String

    @ViewBuilder
    func body(content: Content) -> some View {
        if enabled {
            content.searchable(text: $text, prompt: prompt)
        } else {
            content
        }
    }
}

/// Non-ScrollView reviewers sheet content for `ImageRenderer` headless snapshots.
public struct PullRequestReviewersContentView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    public let number: Int
    public let repository: String
    public let candidates: [PullRequestReviewerEntry]
    public let readOnlyReason: String?

    public init(
        number: Int,
        repository: String,
        candidates: [PullRequestReviewerEntry],
        readOnlyReason: String? = nil
    ) {
        self.number = number
        self.repository = repository
        self.candidates = candidates
        self.readOnlyReason = readOnlyReason
    }

    public var body: some View {
        let sorted = candidates.sorted { lhs, rhs in
            if lhs.isRequested != rhs.isRequested { return lhs.isRequested }
            return lhs.login.localizedCaseInsensitiveCompare(rhs.login) == .orderedAscending
        }
        return VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            VStack(alignment: .leading, spacing: 2) {
                Text(localized("Request review")).font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                Text(PullRequestNumberFormatting.targetSubtitle(number: number, repository: repository)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }
            if let readOnlyReason, !readOnlyReason.isEmpty {
                Text(readOnlyReason).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            VStack(spacing: 0) {
                ForEach(Array(sorted.enumerated()), id: \.element.id) { index, candidate in
                    if index > 0 { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
                    HStack(spacing: 12) {
                        PullRequestAvatarView(login: candidate.login, avatarUrl: candidate.avatarUrl, size: 32)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(candidate.name ?? candidate.login).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color).lineLimit(1)
                            Text(candidate.isTeam ? localized("\(candidate.login) · Team") : candidate.login).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                        }
                        Spacer(minLength: 8)
                        if candidate.isRequested {
                            HStack(spacing: 5) {
                                Text(localized("Requested")).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                                Image(systemName: "checkmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(palette.icon.color)
                            }
                        } else {
                            Image(systemName: "plus").font(.system(size: 15, weight: .medium)).foregroundStyle(palette.iconMuted.color)
                        }
                    }
                    .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.vertical, 10).frame(minHeight: 58)
                }
            }
            .goatCardStyle(palette)
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding).frame(maxWidth: .infinity, alignment: .leading).background(palette.sheet.color)
    }
}
