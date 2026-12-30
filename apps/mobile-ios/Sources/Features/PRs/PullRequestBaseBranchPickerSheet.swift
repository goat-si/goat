import SwiftUI

public struct PullRequestBaseBranchPickerSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    public let target: GoatPullRequestTarget
    public let currentBaseBranch: String
    public let headBranch: String
    public let client: any PullRequestExtendedOperationsProviding
    public let canEdit: Bool
    public let onUpdated: () -> Void

    @State private var query = ""
    @State private var result: PullRequestBaseCandidatesResult?
    @State private var isLoading = false
    @State private var isSaving = false
    @State private var pendingBranch: String?
    @State private var errorMessage: String?

    public init(
        target: GoatPullRequestTarget,
        currentBaseBranch: String,
        headBranch: String = "",
        client: any PullRequestExtendedOperationsProviding,
        canEdit: Bool = true,
        onUpdated: @escaping () -> Void = {}
    ) {
        self.target = target
        self.currentBaseBranch = currentBaseBranch
        self.headBranch = headBranch
        self.client = client
        self.canEdit = canEdit
        self.onUpdated = onUpdated
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var filteredBranches: [String] {
        let all = (result?.branches ?? []).filter { headBranch.isEmpty || !$0.utf8.elementsEqual(headBranch.utf8) }
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return all }
        return all.filter { $0.lowercased().contains(q) }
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
            .navigationTitle(PullRequestExtendedL10n.baseBranchTitle(locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { dismiss() }
                }
            }
            .confirmationDialog(
                pendingBranch.map { PullRequestExtendedL10n.confirmBaseChangeTitle(branch: $0, locale: effectiveLocale) } ?? "",
                isPresented: Binding(get: { pendingBranch != nil }, set: { if !$0 { pendingBranch = nil } }),
                titleVisibility: .visible
            ) {
                if let branch = pendingBranch {
                    Button(PullRequestExtendedL10n.confirmBaseChangeAction(locale: effectiveLocale)) {
                        Task { await applyBaseBranch(branch) }
                    }
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {
                        pendingBranch = nil
                    }
                }
            }
        }
        #if os(iOS)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        #endif
        .task { await load() }
    }

    @ViewBuilder
    private var contentBody: some View {
        if isLoading && result == nil {
            GoatLoadingSkeletonView(label: PullRequestExtendedL10n.baseBranchTitle(locale: effectiveLocale), rowCount: 4)
        } else if let errorMessage, result == nil {
            GoatErrorStateView(
                title: PullRequestExtendedL10n.baseBranchTitle(locale: effectiveLocale),
                message: errorMessage,
                onRetry: { Task { await load() } }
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
                    if filteredBranches.isEmpty {
                        Text(PullRequestExtendedL10n.noCandidates(locale: effectiveLocale))
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(GoatTokens.Layout.cardPadding)
                    } else {
                        ForEach(Array(filteredBranches.enumerated()), id: \.offset) { _, branch in
                            let isCurrent = branch.utf8.elementsEqual(currentBaseBranch.utf8)
                            Button {
                                guard !isCurrent else { return }
                                pendingBranch = branch
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: "arrow.triangle.branch")
                                        .font(.system(size: 14, weight: .medium))
                                        .foregroundStyle(palette.iconMuted.color)
                                    Text(branch)
                                        .font(GoatTokens.Typography.body)
                                        .foregroundStyle(palette.foreground.color)
                                    Spacer(minLength: 4)
                                    if isCurrent {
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
                            .disabled(!canEdit || isSaving || isCurrent)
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

    private func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            result = try await client.loadPullRequestBaseCandidates(target: target)
        } catch {
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    private func applyBaseBranch(_ branch: String) async {
        guard canEdit, !isSaving else { return }
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            _ = try await client.updatePullRequestBaseBranch(target: target, baseRefName: branch)
            pendingBranch = nil
            onUpdated()
            dismiss()
        } catch {
            pendingBranch = nil
            errorMessage = PullRequestErrorText.message(error)
        }
    }
}
