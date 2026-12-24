import SwiftUI

/// Overview metadata card for phone-allowed PR candidate pickers (`U-P0-4`, `U-P1-2`):
/// Assignees (`pull_request_assignee_candidates` / `pull_request_set_assignees`),
/// Milestone (`pull_request_milestone_candidates` / `pull_request_set_milestone`),
/// and Base Branch (`pull_request_base_candidates` / `pull_request_update { baseRefName }`).
public struct PullRequestCandidateMetadataCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let viewModel: PullRequestDetailViewModel
    public let detail: PullRequestDetailRecord

    @State private var extendedCaps = PullRequestExtendedCapabilities()
    @State private var activeSheet: PickerSheet?
    @State private var metadataLoadGeneration: UInt64 = 0

    private enum PickerSheet: String, Identifiable {
        case assignees
        case milestone
        case baseBranch
        var id: String { rawValue }
    }

    public init(viewModel: PullRequestDetailViewModel, detail: PullRequestDetailRecord) {
        self.viewModel = viewModel
        self.detail = detail
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var supportsExtendedOperations: Bool {
        viewModel.coordinator.underlyingClient is any PullRequestExtendedOperationsProviding
    }

    private var isOpen: Bool {
        detail.entry.state == .open || detail.entry.state == .draft
    }

    public var body: some View {
        if supportsExtendedOperations {
            let client: any PullRequestExtendedOperationsProviding = viewModel.coordinator.client
            VStack(alignment: .leading, spacing: 0) {
                assigneesRow
                hairline
                milestoneRow
                hairline
                baseBranchRow
            }
            .goatCardStyle(palette)
            .task(id: "\(viewModel.target.storageKey):\(viewModel.coordinator.refreshNonce(for: viewModel.target))") {
                await reloadMetadata(using: client, bumpRefresh: false)
            }
            .sheet(item: $activeSheet) { sheet in
                switch sheet {
                case .assignees:
                    PullRequestAssigneePickerSheet(
                        target: viewModel.target,
                        client: client,
                        canEdit: viewModel.canWrite && extendedCaps.canEditAssignees,
                        onUpdated: { Task { await reloadMetadata(using: client, bumpRefresh: true) } }
                    )
                case .milestone:
                    PullRequestMilestonePickerSheet(
                        target: viewModel.target,
                        client: client,
                        currentMilestone: extendedCaps.currentMilestone,
                        canEdit: viewModel.canWrite && extendedCaps.canEditMilestone,
                        onUpdated: { Task { await reloadMetadata(using: client, bumpRefresh: true) } }
                    )
                case .baseBranch:
                    PullRequestBaseBranchPickerSheet(
                        target: viewModel.target,
                        currentBaseBranch: detail.entry.baseBranch,
                        headBranch: detail.entry.headBranch,
                        client: client,
                        canEdit: viewModel.canWrite && isOpen && extendedCaps.canEditBaseBranch,
                        onUpdated: {
                            viewModel.coordinator.bumpRefresh(for: viewModel.target)
                            Task { await viewModel.loadAll() }
                        }
                    )
                }
            }
        }
    }

    private var assigneesRow: some View {
        let canEdit = viewModel.canWrite && extendedCaps.canEditAssignees
        let summary: String = {
            let names = extendedCaps.currentAssignees.map { $0.name ?? "@\($0.login)" }
            return names.isEmpty ? PullRequestExtendedL10n.noneLabel(locale: effectiveLocale) : names.joined(separator: ", ")
        }()
        return metadataRow(
            symbol: "person.badge.plus",
            title: PullRequestExtendedL10n.assigneesTitle(locale: effectiveLocale),
            value: summary,
            interactive: canEdit
        ) {
            activeSheet = .assignees
        }
    }

    private var milestoneRow: some View {
        let canEdit = viewModel.canWrite && extendedCaps.canEditMilestone
        let summary = extendedCaps.currentMilestone?.title ?? PullRequestExtendedL10n.noneLabel(locale: effectiveLocale)
        return metadataRow(
            symbol: "flag",
            title: PullRequestExtendedL10n.milestoneTitle(locale: effectiveLocale),
            value: summary,
            interactive: canEdit
        ) {
            activeSheet = .milestone
        }
    }

    private var baseBranchRow: some View {
        let canEdit = viewModel.canWrite && isOpen && extendedCaps.canEditBaseBranch
        let summary = detail.entry.baseBranch.isEmpty
            ? PullRequestExtendedL10n.noneLabel(locale: effectiveLocale)
            : detail.entry.baseBranch
        return metadataRow(
            symbol: "arrow.triangle.branch",
            title: PullRequestExtendedL10n.baseBranchTitle(locale: effectiveLocale),
            value: summary,
            interactive: canEdit
        ) {
            activeSheet = .baseBranch
        }
    }

    private func metadataRow(
        symbol: String,
        title: String,
        value: String,
        interactive: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: symbol)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 20)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(value)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 4)
                if interactive {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!interactive)
    }

    private var hairline: some View {
        Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
    }

    private func reloadMetadata(
        using client: any PullRequestExtendedOperationsProviding,
        bumpRefresh: Bool
    ) async {
        metadataLoadGeneration &+= 1
        let gen = metadataLoadGeneration
        if bumpRefresh {
            viewModel.coordinator.bumpRefresh(for: viewModel.target)
        }
        if let loaded = try? await client.loadPullRequestExtendedCapabilities(target: viewModel.target),
           gen == metadataLoadGeneration,
           !Task.isCancelled {
            extendedCaps = loaded
        }
    }
}

// MARK: - Assignee Picker Sheet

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
        let all = (result?.branches ?? []).filter { headBranch.isEmpty || $0 != headBranch }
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
                        ForEach(filteredBranches, id: \.self) { branch in
                            let isCurrent = branch == currentBaseBranch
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
