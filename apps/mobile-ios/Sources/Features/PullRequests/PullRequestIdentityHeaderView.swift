import SwiftUI

/// Shared Pull Request identity header (RN `PullRequestIdentity.tsx:13-76`).
/// Rendered above the Overview / Guide / Activity segmented control across all three tabs.
public struct PullRequestIdentityHeaderView: View {
    @Environment(\.goatPalette) private var palette
    public let viewModel: PullRequestDetailViewModel

    public init(viewModel: PullRequestDetailViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        if let detail = viewModel.detail {
            let entry = detail.entry
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    statusMenu(entry: entry, canWrite: viewModel.canWrite)
                    Spacer(minLength: 4)
                    PullRequestDiffStatsView(
                        additions: entry.additions,
                        deletions: entry.deletions,
                        compact: true
                    )
                    Text(entry.changedFiles == 1 ? "1 file" : "\(entry.changedFiles) files")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }

                Text(entry.title)
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)

                HStack(spacing: 8) {
                    PullRequestAvatarView(
                        login: entry.author?.login,
                        avatarUrl: entry.author?.avatarUrl,
                        size: 20
                    )
                    Text(entry.author?.login ?? "Unknown author")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text("·")
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text("Updated \(PullRequestTimeFormatting.relativeLabel(fromMs: entry.updatedAtMs))")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                }

                HStack(spacing: 6) {
                    branchCopyButton(branch: entry.baseBranch, roleLabel: "base branch")
                    Image(systemName: "arrow.left")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                    branchCopyButton(branch: entry.headBranch, roleLabel: "head branch")
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        }
    }

    private func branchCopyButton(branch: String, roleLabel: String) -> some View {
        Button {
            PullRequestClipboardHelper.copy(branch)
            viewModel.showFeedback("Copied branch \(branch).", isError: false)
        } label: {
            HStack(spacing: 4) {
                Text(branch)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "doc.on.doc")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Copy \(roleLabel) \(branch)")
    }

    @ViewBuilder
    private func statusMenu(entry: PullRequestListEntry, canWrite: Bool) -> some View {
        let isOpen = entry.state == .open || entry.state == .draft
        let isDraft = entry.isDraft || entry.state == .draft
        let tint = statusTint(entry)
        let badge = HStack(spacing: 6) {
            PullRequestStatusGlyphView(
                state: entry.state,
                isDraft: entry.isDraft,
                mergeability: entry.mergeability,
                size: 14
            )
            Text(isDraft && isOpen ? "Draft" : entry.state.rawValue)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(tint)
            if canWrite {
                Image(systemName: "chevron.down")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(tint.opacity(0.14))
        .clipShape(Capsule())

        if canWrite {
            Menu {
                if isOpen && isDraft {
                    Button {
                        Task { await viewModel.runAction(.ready) }
                    } label: {
                        Label("Ready for review", systemImage: "checkmark.circle")
                    }
                }
                if isOpen && !isDraft {
                    Button {
                        Task { await viewModel.runAction(.draft) }
                    } label: {
                        Label("Convert to draft", systemImage: "doc.badge.ellipsis")
                    }
                }
                if isOpen {
                    Button(role: .destructive) {
                        viewModel.requestConfirmation(for: .close)
                    } label: {
                        Label("Close", systemImage: "xmark.circle")
                    }
                }
                if entry.state == .closed {
                    Button {
                        viewModel.requestConfirmation(for: .reopen)
                    } label: {
                        Label("Reopen", systemImage: "arrow.uturn.left.circle")
                    }
                }
                if entry.state == .merged {
                    Button(role: .destructive) {
                        viewModel.requestConfirmation(for: .revert)
                    } label: {
                        Label("Revert", systemImage: "arrow.uturn.backward")
                    }
                }
            } label: {
                badge
            }
            .disabled(viewModel.isPerformingAction)
        } else {
            badge
        }
    }

    private func statusTint(_ entry: PullRequestListEntry) -> Color {
        switch entry.state {
        case .merged: return palette.prMerged.color
        case .closed: return palette.prClosed.color
        case .draft: return palette.prDraft.color
        case .open: return entry.isDraft ? palette.prDraft.color : palette.prOpen.color
        }
    }
}

/// Shared drawability checks and navigation helpers for PR thread/agent actions (P6G4-04, P6G4-08, P6G4-09).
@MainActor
enum PullRequestThreadNavigationHelper {
    static func canDrawDraft(navigator: GoatNavigator?) -> Bool {
        navigator?.registry.canDraw(.thread(.draft(GoatThreadDraft()))) == true
    }

    static func canDrawExisting(
        id: String,
        environmentId: String,
        fallbackEnvironmentId: String,
        navigator: GoatNavigator?
    ) -> Bool {
        let resolvedEnv = environmentId.isEmpty ? fallbackEnvironmentId : environmentId
        return navigator?.registry.canDraw(
            .thread(.existing(GoatThreadRef(environmentId: resolvedEnv, threadId: id)))
        ) == true
    }

    static func drawableLinkedThreads(
        from threads: [PullRequestLinkedThread],
        target: GoatPullRequestTarget,
        navigator: GoatNavigator?
    ) -> [PullRequestLinkedThread] {
        threads.filter {
            canDrawExisting(
                id: $0.id,
                environmentId: $0.environmentId,
                fallbackEnvironmentId: target.environmentId,
                navigator: navigator
            )
        }
    }

    static func singleDefaultThread(from threads: [PullRequestLinkedThread]) -> PullRequestLinkedThread? {
        guard threads.count == 1, let only = threads.first, !only.isSettled, !only.isArchived else { return nil }
        return only
    }

    static func shouldChooseThread(threads: [PullRequestLinkedThread]) -> Bool {
        !threads.isEmpty && singleDefaultThread(from: threads) == nil
    }

    static func openLinkedThread(
        _ thread: PullRequestLinkedThread,
        target: GoatPullRequestTarget,
        navigator: GoatNavigator?
    ) {
        guard let navigator else { return }
        let resolvedEnv = thread.environmentId.isEmpty ? target.environmentId : thread.environmentId
        let route: GoatRoute = .thread(.existing(GoatThreadRef(environmentId: resolvedEnv, threadId: thread.id)))
        guard navigator.registry.canDraw(route) else { return }
        navigator.navigate(route)
    }

    static func launchDraftThread(
        prompt: String,
        target: GoatPullRequestTarget,
        navigator: GoatNavigator?
    ) {
        guard let navigator else { return }
        let draft = GoatThreadDraft(
            environmentId: target.environmentId,
            projectId: target.projectId,
            defaultMachine: false,
            extras: [
                "pullRequestNumber": "\(target.number)",
                "pullRequestRepository": target.repository,
                "prompt": prompt,
            ]
        )
        let route: GoatRoute = .thread(.draft(draft))
        guard navigator.registry.canDraw(route) else { return }
        navigator.navigate(route)
    }
}

/// Shared RN thread-chooser submenu items (`pullRequestAgentTasks.ts:20-48`):
/// optional "Start a new thread", active threads, and a "Settled threads" submenu.
struct PullRequestAgentThreadMenuContent: View {
    let threads: [PullRequestLinkedThread]
    let allowArchived: Bool
    let canStartNew: Bool
    let onStartNew: () -> Void
    let onSelectThread: (PullRequestLinkedThread) -> Void

    var body: some View {
        let active = threads.filter { !$0.isSettled }
        let settled = threads.filter(\.isSettled)
        if canStartNew {
            Button(action: onStartNew) {
                Label("Start a new thread", systemImage: "plus")
            }
        }
        ForEach(active) { thread in
            Button { onSelectThread(thread) } label: {
                Label(thread.title, systemImage: "bubble.left.and.bubble.right")
            }
            .disabled(!allowArchived && thread.isArchived)
        }
        if !settled.isEmpty {
            Menu {
                ForEach(settled) { thread in
                    Button { onSelectThread(thread) } label: {
                        Label(thread.title, systemImage: "bubble.left.and.bubble.right")
                    }
                    .disabled(!allowArchived && thread.isArchived)
                }
            } label: {
                Label("Settled threads", systemImage: "checkmark.circle")
            }
        }
    }
}
