import SwiftUI

public struct PullRequestAssigneePickerSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    public let target: GoatPullRequestTarget
    public let client: any PullRequestExtendedOperationsProviding
    public let canEdit: Bool
    public let onUpdated: () -> Void

    @State private var query = ""
    @State private var result: PullRequestAssigneeCandidatesResult?
    @State private var isLoading = false
    @State private var busyID: String?
    @State private var errorMessage: String?
    @State private var loadGeneration: UInt64 = 0
    @State private var hasSearchedRemotely = false

    public init(
        target: GoatPullRequestTarget,
        client: any PullRequestExtendedOperationsProviding,
        canEdit: Bool = true,
        onUpdated: @escaping () -> Void = {}
    ) {
        self.target = target
        self.client = client
        self.canEdit = canEdit
        self.onUpdated = onUpdated
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var filteredCandidates: [PullRequestAssigneeCandidateItem] {
        let all = result?.candidates ?? []
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return all }
        return all.filter {
            $0.login.lowercased().contains(q) || ($0.name?.lowercased().contains(q) ?? false)
        }
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                searchField
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                contentBody
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(PullRequestExtendedL10n.assigneesTitle(locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionDone, locale: effectiveLocale)) { dismiss() }
                }
            }
        }
        #if os(iOS)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        #endif
        .task { await load(search: nil) }
        .task(id: query) {
            let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty {
                guard hasSearchedRemotely else { return }
                await load(search: nil)
                return
            }
            guard result?.truncated == true || hasSearchedRemotely else { return }
            try? await Task.sleep(for: .milliseconds(220))
            guard !Task.isCancelled else { return }
            await load(search: trimmed)
        }
    }

    private var searchField: some View {
        TextField(PullRequestExtendedL10n.searchPlaceholder(locale: effectiveLocale), text: $query)
            .font(GoatTokens.Typography.body)
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(palette.card.color)
    }

    @ViewBuilder
    private var contentBody: some View {
        if isLoading && result == nil {
            GoatLoadingSkeletonView(label: PullRequestExtendedL10n.assigneesTitle(locale: effectiveLocale), rowCount: 4)
        } else if let errorMessage, result == nil {
            GoatErrorStateView(
                title: PullRequestExtendedL10n.assigneesTitle(locale: effectiveLocale),
                message: errorMessage,
                onRetry: { Task { await load(search: query.isEmpty ? nil : query) } }
            )
        } else {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if let errorMessage {
                        Text(errorMessage)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .padding(GoatTokens.Layout.cardPadding)
                    }
                    if filteredCandidates.isEmpty {
                        Text(PullRequestExtendedL10n.noCandidates(locale: effectiveLocale))
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(GoatTokens.Layout.cardPadding)
                    } else {
                        ForEach(filteredCandidates) { candidate in
                            Button {
                                Task { await toggle(candidate) }
                            } label: {
                                HStack(spacing: 10) {
                                    PullRequestAvatarView(login: candidate.login, avatarUrl: candidate.avatarUrl, size: 28)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(candidate.name ?? candidate.login)
                                            .font(GoatTokens.Typography.body)
                                            .foregroundStyle(palette.foreground.color)
                                        Text("@\(candidate.login)")
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                    }
                                    Spacer(minLength: 4)
                                    if busyID == candidate.id {
                                        ProgressView().controlSize(.small)
                                    } else if candidate.isAssigned {
                                        Image(systemName: "checkmark")
                                            .font(.system(size: 14, weight: .semibold))
                                            .foregroundStyle(palette.primary.color)
                                    }
                                }
                                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                                .padding(.vertical, 10)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(!canEdit || busyID != nil)
                            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                        }
                    }
                    if result?.truncated == true {
                        Text(PullRequestExtendedL10n.truncatedHint(locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(GoatTokens.Layout.cardPadding)
                    }
                }
            }
        }
    }

    private func load(search: String?) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        isLoading = true
        errorMessage = nil
        defer {
            if gen == loadGeneration { isLoading = false }
        }
        do {
            let loaded = try await client.loadPullRequestAssigneeCandidates(target: target, query: search)
            guard gen == loadGeneration, !Task.isCancelled else { return }
            result = loaded
            hasSearchedRemotely = (search != nil)
        } catch {
            guard gen == loadGeneration, !Task.isCancelled else { return }
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    private func toggle(_ candidate: PullRequestAssigneeCandidateItem) async {
        guard canEdit, busyID == nil else { return }
        busyID = candidate.id
        errorMessage = nil
        defer { busyID = nil }
        do {
            try await client.setPullRequestAssignees(
                target: target,
                assignees: [candidate.id],
                assigned: !candidate.isAssigned
            )
            let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
            await load(search: trimmed.isEmpty ? nil : trimmed)
            onUpdated()
        } catch {
            errorMessage = PullRequestErrorText.message(error)
        }
    }
}

// MARK: - Milestone Picker Sheet
