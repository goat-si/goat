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
