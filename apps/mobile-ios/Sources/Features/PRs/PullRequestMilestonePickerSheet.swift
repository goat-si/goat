import SwiftUI

public struct PullRequestMilestonePickerSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    public let target: GoatPullRequestTarget
    public let client: any PullRequestExtendedOperationsProviding
    public let currentMilestone: PullRequestMilestoneCandidateItem?
    public let canEdit: Bool
    public let onUpdated: () -> Void

    @State private var query = ""
    @State private var result: PullRequestMilestoneCandidatesResult?
    @State private var isLoading = false
    @State private var isSaving = false
    @State private var errorMessage: String?
    @State private var loadGeneration: UInt64 = 0
    @State private var hasSearchedRemotely = false

    public init(
        target: GoatPullRequestTarget,
        client: any PullRequestExtendedOperationsProviding,
        currentMilestone: PullRequestMilestoneCandidateItem? = nil,
        canEdit: Bool = true,
        onUpdated: @escaping () -> Void = {}
    ) {
        self.target = target
        self.client = client
        self.currentMilestone = currentMilestone
        self.canEdit = canEdit
        self.onUpdated = onUpdated
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var filtered: [PullRequestMilestoneCandidateItem] {
        let all = result?.candidates ?? []
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return all }
        return all.filter {
            $0.title.lowercased().contains(q) || ($0.description?.lowercased().contains(q) ?? false)
        }
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                TextField(PullRequestExtendedL10n.searchPlaceholder(locale: effectiveLocale), text: $query)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .background(palette.card.color)
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                contentBody
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(PullRequestExtendedL10n.milestoneTitle(locale: effectiveLocale))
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
            try? await Task.sleep(for: .milliseconds(220))
            guard !Task.isCancelled else { return }
            await load(search: trimmed)
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        if isLoading && result == nil {
            GoatLoadingSkeletonView(label: PullRequestExtendedL10n.milestoneTitle(locale: effectiveLocale), rowCount: 4)
        } else if let errorMessage, result == nil {
            GoatErrorStateView(
                title: PullRequestExtendedL10n.milestoneTitle(locale: effectiveLocale),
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
                    if canEdit {
                        Button {
                            Task { await select(nil) }
                        } label: {
                            HStack {
                                Text(PullRequestExtendedL10n.clearMilestone(locale: effectiveLocale))
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Spacer(minLength: 4)
                                if currentMilestone == nil && !(result?.candidates.contains(where: \.isCurrent) ?? false) {
                                    Image(systemName: "checkmark")
                                        .font(.system(size: 14, weight: .semibold))
                                        .foregroundStyle(palette.primary.color)
                                }
                            }
                            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                            .padding(.vertical, 12)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(isSaving)
                        Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                    }
                    ForEach(filtered) { item in
                        let isSelected = item.isCurrent || currentMilestone?.number == item.number
                        Button {
                            Task { await select(item.number) }
                        } label: {
                            HStack(spacing: 10) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(item.title)
                                        .font(GoatTokens.Typography.body)
                                        .foregroundStyle(palette.foreground.color)
                                    if let desc = item.description, !desc.isEmpty {
                                        Text(desc)
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .lineLimit(2)
                                    }
                                }
                                Spacer(minLength: 4)
                                if isSelected {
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
                        .disabled(!canEdit || isSaving)
                        Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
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
            let loaded = try await client.loadPullRequestMilestoneCandidates(target: target, query: search)
            guard gen == loadGeneration, !Task.isCancelled else { return }
            result = loaded
            hasSearchedRemotely = (search != nil)
        } catch {
            guard gen == loadGeneration, !Task.isCancelled else { return }
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    private func select(_ number: Int?) async {
        guard canEdit, !isSaving else { return }
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            try await client.setPullRequestMilestone(target: target, milestoneNumber: number)
            onUpdated()
            dismiss()
        } catch {
            errorMessage = PullRequestErrorText.message(error)
        }
    }
}

// MARK: - Base Branch Picker Sheet
