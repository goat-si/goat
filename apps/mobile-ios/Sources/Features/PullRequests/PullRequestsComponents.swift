import SwiftUI

struct PrActionFeedbackBanner: View {
    @Environment(\.goatPalette) private var palette
    let message: String
    let tone: PrActionMessageTone

    var body: some View {
        HStack(spacing: 6) {
            if let symbol {
                Image(systemName: symbol)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(foregroundColor)
            }
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(foregroundColor)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var symbol: String? {
        switch tone {
        case .neutral: return nil
        case .success: return "checkmark.circle"
        case .warning: return "exclamationmark.triangle"
        case .error: return "xmark.octagon"
        }
    }

    private var foregroundColor: Color {
        switch tone {
        case .neutral: return palette.foregroundMuted.color
        case .success: return palette.foreground.color
        case .warning: return palette.warning.color
        case .error: return palette.danger.color
        }
    }
}

struct PrMergeMethodSegmentedControl: View {
    @Environment(\.goatPalette) private var palette
    @Binding var selection: PrMergeMethod

    var body: some View {
        HStack(spacing: 4) {
            ForEach(PrMergeMethod.allCases) { method in
                let isSelected = selection == method
                Button {
                    selection = method
                } label: {
                    Text(method.rawValue)
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget - 6)
                        .background(isSelected ? palette.primary.color : Color.clear)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .padding(.vertical, 3)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Merge method \(method.rawValue)")
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(.horizontal, 3)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 13, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

struct PrStatusBadgeView: View {
    @Environment(\.goatPalette) private var palette
    let state: PrState

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: symbol)
                .font(.system(size: 11, weight: .semibold))
            Text(state.rawValue)
                .font(GoatTokens.Typography.badge)
        }
        .foregroundStyle(tint)
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(tint.opacity(0.12))
        .clipShape(Capsule())
    }

    private var tint: Color {
        switch state {
        case .open: return palette.prOpen.color
        case .merged: return palette.prMerged.color
        case .closed: return palette.prClosed.color
        case .draft: return palette.prDraft.color
        }
    }

    private var symbol: String {
        switch state {
        case .open: return "arrow.triangle.pull"
        case .merged: return "arrow.triangle.merge"
        case .closed: return "xmark.circle"
        case .draft: return "doc.badge.ellipsis"
        }
    }
}

struct PrListRowView: View {
    @Environment(\.goatPalette) private var palette
    let summary: PrSummaryItem
    let onTap: () -> Void
    let onToggleWatch: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Button(action: onTap) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        PrStatusBadgeView(state: summary.state)
                        Text("#\(summary.number)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        Text(summary.repo)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        Spacer()
                    }

                    Text(summary.title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                        .lineLimit(2)

                    HStack(spacing: 10) {
                        checkRollupLabel
                        Text("\(summary.changedFilesCount) files")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        Text("+\(summary.additions)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.diffAddForeground.color)
                            .goatTabularDigits()
                        Text("-\(summary.deletions)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.diffRemoveForeground.color)
                            .goatTabularDigits()
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Pull request #\(summary.number), \(summary.state.rawValue), \(summary.title)")

            Button(action: onToggleWatch) {
                Image(systemName: summary.watched ? "bell.fill" : "bell")
                    .font(.system(size: 16, weight: .medium))
                    // PHIL-03: Tactile monochrome ink for watch state instead of chromatic focus blue.
                    .foregroundStyle(summary.watched ? palette.foreground.color : palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(summary.watched ? "Unwatch pull request #\(summary.number)" : "Watch pull request #\(summary.number)")
        }
        .padding(.leading, GoatTokens.Layout.cardPadding)
        .padding(.trailing, 4)
        .padding(.vertical, 12)
    }

    private var checkRollupLabel: some View {
        // PHIL-02: Healthy/passing checks stay calm monochrome; chromatic hue surfaces only failing/pending exceptions.
        let color: Color
        switch summary.checkRollup.state {
        case .failing: color = palette.danger.color
        case .pending: color = palette.warning.color
        case .passing, .cancelled, .empty: color = palette.foregroundMuted.color
        }
        return Text("\(summary.checkRollup.passed)/\(summary.checkRollup.total) checks")
            .font(GoatTokens.Typography.badge)
            .foregroundStyle(color)
            .goatTabularDigits()
    }
}

struct PrDetailSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PullRequestsViewModel
    let onInspectDiff: (PrDetailItem) -> Void

    var body: some View {
        NavigationStack {
            Group {
                switch viewModel.detailState {
                case .idle, .loading:
                    GoatLoadingSkeletonView(label: "Loading pull request", rowCount: 3)
                case .failed(let message):
                    GoatErrorStateView(
                        title: "Could not load PR",
                        message: message,
                        onRetry: {
                            if let id = viewModel.selectedPrID {
                                Task { await viewModel.openDetail(prID: id) }
                            }
                        }
                    )
                case .loaded(let detail):
                    detailContent(detail)
                }
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(viewModel.activeDetail.map { "PR #\($0.summary.number)" } ?? "Pull Request")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { viewModel.closeDetail() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
            .confirmationDialog(
                viewModel.pendingConfirmation?.title ?? "",
                isPresented: Binding(
                    get: { viewModel.pendingConfirmation != nil },
                    set: { if !$0 { viewModel.cancelConfirmation() } }
                ),
                titleVisibility: .visible
            ) {
                if let pending = viewModel.pendingConfirmation {
                    Button(
                        pending.confirmButtonTitle,
                        role: pending.isDestructive ? .destructive : nil
                    ) {
                        Task { await viewModel.confirmPendingAction() }
                    }
                    Button("Cancel", role: .cancel) {
                        viewModel.cancelConfirmation()
                    }
                }
            } message: {
                if let pending = viewModel.pendingConfirmation {
                    Text("Verified head SHA \(pending.shortSHA). Action fails closed if remote head changed.")
                }
            }
        }
    }

    private func detailContent(_ detail: PrDetailItem) -> some View {
        let s = detail.summary
        let mergeBlockedReason = viewModel.mergeGuardFailureReason(for: detail)

        return ScrollView {
            VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        PrStatusBadgeView(state: s.state)
                        // PHIL-02: Default healthy mergeable state stays quiet; surface abnormal mergeability only.
                        if s.state == .open && s.mergeable != .mergeable {
                            Text(s.mergeable.label)
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(s.mergeable == .conflicting ? palette.danger.color : palette.warning.color)
                        }
                        Spacer()
                        Text(String(s.headSHA.prefix(7)))
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Text(s.title)
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("\(s.headRef) → \(s.baseRef) · by \(s.author)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if !detail.body.isEmpty {
                        Text(detail.body)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                    }
                    HStack(spacing: 10) {
                        GoatPrimaryButton("Inspect Diff (\(s.changedFilesCount) files)", systemImage: "doc.text.magnifyingglass") {
                            onInspectDiff(detail)
                        }
                        GoatSecondaryButton(s.watched ? "Watching" : "Watch", systemImage: s.watched ? "bell.fill" : "bell") {
                            Task { await viewModel.toggleWatch(prID: s.prID, currentlyWatched: s.watched) }
                        }
                    }
                }
                .padding(GoatTokens.Layout.cardPadding)
                .goatCardStyle(palette)

                if let msg = viewModel.detailActionMessage {
                    PrActionFeedbackBanner(message: msg, tone: viewModel.actionMessageTone)
                }

                checksCard(detail)
                reviewsCard(detail)
                actionsCard(detail, mergeBlockedReason: mergeBlockedReason)
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    private func checksCard(_ detail: PrDetailItem) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Checks (\(detail.summary.checkRollup.passed)/\(detail.summary.checkRollup.total))")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
                Spacer()
                Text(detail.summary.checkRollup.state.label)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if detail.checks.isEmpty {
                Text("No check runs reported yet.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ForEach(detail.checks) { check in
                    HStack(spacing: 8) {
                        Image(systemName: checkSymbol(check.conclusion))
                            .foregroundStyle(checkColor(check.conclusion))
                        Text(check.name)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                        Spacer()
                        Text(check.conclusion.displayLabel)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func reviewsCard(_ detail: PrDetailItem) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Reviews & Comments (\(detail.reviewComments.count))")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
                .goatTabularDigits()
            if detail.reviewComments.isEmpty {
                Text("No review comments yet.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                // PHIL-01: Flat embedded rows separated by hairlines inside reviewsCard (zero nested card-in-card).
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(detail.reviewComments.enumerated()), id: \.element.id) { index, comment in
                        if index > 0 {
                            Divider().overlay(palette.border.color)
                        }
                        DiffReviewCommentPreviewCard(comment: comment, isEmbedded: true)
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func actionsCard(_ detail: PrDetailItem, mergeBlockedReason: String?) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Actions")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            // PHIL-05: Unified segmented control grammar for mutually exclusive merge methods.
            PrMergeMethodSegmentedControl(selection: $viewModel.selectedMergeMethod)

            if let mergeBlockedReason {
                Text(mergeBlockedReason)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.warning.color)
            }

            HStack(spacing: 8) {
                GoatPrimaryButton(
                    "\(viewModel.selectedMergeMethod.rawValue) Merge",
                    systemImage: "arrow.triangle.merge",
                    isDisabled: mergeBlockedReason != nil || viewModel.isPerformingAction
                ) {
                    viewModel.requestMergeConfirmation()
                }
                GoatSecondaryButton("Approve", systemImage: "checkmark", isDisabled: viewModel.isPerformingAction) {
                    viewModel.requestApproveConfirmation()
                }
            }

            HStack(spacing: 8) {
                TextField("Review note for Request Changes…", text: $viewModel.reviewFeedbackDraft)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .accessibilityLabel("Review feedback note")
                GoatSecondaryButton("Request Changes", isDestructive: true, isDisabled: viewModel.isPerformingAction) {
                    viewModel.requestChangesConfirmation()
                }
            }

            // PHIL-04: Keep Close/Reopen button in invariant silhouette (dimmed when already merged).
            let isMerged = detail.summary.state == .merged
            let isClosed = detail.summary.state == .closed
            GoatSecondaryButton(
                isMerged ? "Merged" : (isClosed ? "Reopen PR" : "Close PR"),
                isDestructive: !isMerged && !isClosed,
                isFullWidth: true,
                isDisabled: isMerged || viewModel.isPerformingAction
            ) {
                viewModel.requestCloseOrReopenConfirmation()
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func checkSymbol(_ conclusion: PrCheckConclusion) -> String {
        switch conclusion {
        case .success: return "checkmark.circle.fill"
        case .failure, .timedOut, .actionRequired: return "xmark.circle.fill"
        case .pending: return "clock.fill"
        case .cancelled, .skipped, .neutral: return "minus.circle.fill"
        }
    }

    private func checkColor(_ conclusion: PrCheckConclusion) -> Color {
        switch conclusion {
        case .success: return palette.statusOnline.color
        case .failure, .timedOut, .actionRequired: return palette.danger.color
        case .pending: return palette.warning.color
        case .cancelled, .skipped, .neutral: return palette.foregroundMuted.color
        }
    }
}
