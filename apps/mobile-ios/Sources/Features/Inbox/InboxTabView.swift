import SwiftUI

public struct InboxTabView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = InboxViewModel()

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "checkmark.circle",
                trailingAccessibilityLabel: "Mark all inbox items read",
                onAccountTap: { workspace.isMachinePickerPresented = true },
                onTrailingTap: {
                    Task {
                        if await viewModel.markAllRead(using: workspace.client) {
                            await workspace.refresh()
                        }
                    }
                }
            ) {
                HStack(spacing: 8) {
                    Text("Inbox")
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    if workspace.needsYouCount > 0 {
                        Text("\(workspace.needsYouCount)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.primaryForeground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(palette.attention.color)
                            .clipShape(Capsule())
                    }
                }
            }

            if let items = workspace.snapshot?.inboxItems {
                bucketFilterBar(items: items)
            }
            Divider().overlay(palette.border.color)

            if let error = viewModel.actionErrorMessage {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.circle")
                        .foregroundStyle(palette.danger.color)
                    Text(error)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                    Spacer()
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 8)
            }

            content
        }
        .background(palette.screen.color)
    }

    private func bucketFilterBar(items: [InboxDecisionItem]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                GoatFilterChip(
                    "All",
                    count: items.count,
                    isSelected: viewModel.filterSelection == .allBuckets
                ) {
                    viewModel.filterSelection = .allBuckets
                }
                ForEach(InboxPriorityBucket.allCases) { bucket in
                    GoatFilterChip(
                        bucket.rawValue,
                        count: viewModel.count(for: bucket, in: items),
                        isSelected: viewModel.filterSelection == .bucket(bucket)
                    ) {
                        viewModel.filterSelection = .bucket(bucket)
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 10)
        }
    }

    @ViewBuilder
    private var content: some View {
        switch workspace.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Checking priority inbox", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                symbolName: "tray.fill",
                title: "Inbox unavailable",
                message: message,
                onRetry: { Task { await workspace.refresh() } }
            )
        case .loaded(let snapshot):
            let sections = viewModel.sections(from: snapshot.inboxItems)
            if sections.isEmpty {
                GoatEmptyStateView(
                    symbolName: "checkmark.circle",
                    title: "All caught up",
                    subtitle: "Approvals, questions, running updates, and snoozed items appear here by priority."
                )
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 14) {
                        ForEach(sections) { section in
                            VStack(alignment: .leading, spacing: 10) {
                                InboxBucketSectionHeader(bucket: section.bucket, count: section.items.count)
                                ForEach(section.items) { item in
                                    InboxDecisionCard(
                                        item: item,
                                        isBusy: viewModel.inFlightItemIDs.contains(item.id),
                                        answerDraft: Binding(
                                            get: { viewModel.draftAnswer(for: item.id) },
                                            set: { viewModel.setDraftAnswer($0, for: item.id) }
                                        ),
                                        onApprove: {
                                            Task {
                                                if await viewModel.resolve(
                                                    item: item,
                                                    action: .approve,
                                                    using: workspace.client,
                                                    authorizer: workspace.biometricAuthorizer
                                                ) {
                                                    await workspace.refresh()
                                                }
                                            }
                                        },
                                        onDeny: {
                                            Task {
                                                if await viewModel.resolve(
                                                    item: item,
                                                    action: .deny,
                                                    using: workspace.client,
                                                    authorizer: workspace.biometricAuthorizer
                                                ) {
                                                    await workspace.refresh()
                                                }
                                            }
                                        },
                                        onAnswer: { answer in
                                            Task {
                                                if await viewModel.submitAnswer(itemID: item.id, answer: answer, using: workspace.client) {
                                                    await workspace.refresh()
                                                }
                                            }
                                        },
                                        onSnooze: {
                                            Task {
                                                if await viewModel.snooze(itemID: item.id, using: workspace.client) {
                                                    await workspace.refresh()
                                                }
                                            }
                                        },
                                        onUnsnooze: {
                                            Task {
                                                if await viewModel.unsnooze(itemID: item.id, using: workspace.client) {
                                                    await workspace.refresh()
                                                }
                                            }
                                        },
                                        onMarkRead: {
                                            Task {
                                                if await viewModel.markRead(itemID: item.id, using: workspace.client) {
                                                    await workspace.refresh()
                                                }
                                            }
                                        },
                                        onOpenThread: {
                                            workspace.openThread(id: item.threadID)
                                        }
                                    )
                                }
                            }
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await workspace.refresh()
                }
            }
        }
    }
}
