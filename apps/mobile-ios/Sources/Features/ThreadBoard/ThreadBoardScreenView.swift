import SwiftUI

/// Recessed Precision multi-agent Thread Board screen matching RN `apps/mobile/src/features/board/**`.
///
/// Design invariants (`DESIGN.md` §1.3 `PHIL-01..07`, §10.2):
/// - Recessed floor (`palette.screen`) beneath clean flat `24pt` inset-grouped summary card and
///   `16pt` sibling feed cards with `0.5pt` hairline internal dividers — ZERO nested bordered boxes
///   or pill-in-pill chrome (`PHIL-01`, `INV-03`).
/// - Data before lists (`PHIL-07`): Goal, active agent summary, and urgent escalations sit cleanly
///   above the filtered activity stream.
/// - Pure monochrome chrome (`PHIL-03`), chromatic hue strictly restricted to semantic Urgent/Needs-you
///   signals, `External content` warning shown on untrusted posts, and `>= 44x44pt` touch targets on
///   every interactive control.
public struct ThreadBoardScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadBoardViewModel
    public let onClose: (() -> Void)?

    public init(
        viewModel: ThreadBoardViewModel,
        onClose: (() -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onClose = onClose
    }

    public var body: some View {
        VStack(spacing: 0) {
            boardHeader

            if let error = viewModel.actionErrorMessage {
                actionErrorStrip(error)
            }

            contentBody

            if let snapshot = viewModel.snapshot {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                composerFooter(isReadOnly: snapshot.isReadOnly)
            }
        }
        .background(palette.screen.color.ignoresSafeArea())
        .task(id: viewModel.threadID) {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
        .onDisappear {
            viewModel.stopLiveUpdates()
        }
    }

    // MARK: - Header

    private var boardHeader: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.snapshot?.title ?? "Thread Board")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)

                if let snapshot = viewModel.snapshot {
                    HStack(spacing: 8) {
                        Text("\(viewModel.activeMembers.count) active")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()

                        if viewModel.actionableAttentionCount > 0 {
                            Text("·")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                            Text("\(viewModel.actionableAttentionCount) needs you")
                                .font(GoatTokens.Typography.caption)
                                .fontWeight(.semibold)
                                .foregroundStyle(palette.attention.color)
                                .goatTabularDigits()
                        }

                        if snapshot.isReadOnly {
                            Text("· Read-only")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                Task { await viewModel.load() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Refresh board")

            if let onClose {
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close board")
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .background(palette.screen.color)
    }

    private func actionErrorStrip(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.danger.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.danger.color)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                viewModel.clearActionError()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss board error")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 4)
    }

    // MARK: - Body

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading board", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                symbolName: "rectangle.3.group",
                title: "Board unavailable",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snapshot):
            ScrollViewReader { scrollProxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                        if snapshot.goal != nil || !snapshot.outcomes.isEmpty || !viewModel.activeMembers.isEmpty {
                            insetGroupedOverviewCard(snapshot: snapshot)
                        }

                        if !viewModel.urgentEscalations.isEmpty {
                            urgentEscalationsCard(snapshot: snapshot)
                        }

                        filterStrip

                        activityFeedSection(snapshot: snapshot)
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.vertical, 12)
                }
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: viewModel.highlightedSeq) { _, targetSeq in
                    guard let targetSeq else { return }
                    scrollProxy.scrollTo(Self.postRowID(for: targetSeq), anchor: .center)
                }
            }
        }
    }

    /// RN `24pt` inset-grouped summary card: Goal, Outcomes, and active agents separated by
    /// `0.5pt` hairlines with zero nested sub-cards (`PHIL-01`, `PHIL-07`).
    private func insetGroupedOverviewCard(snapshot: ThreadBoardSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if let goal = snapshot.goal {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Goal")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(goal.title)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    if !goal.summary.isEmpty {
                        Text(goal.summary)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .padding(GoatTokens.Layout.cardPadding)
            }

            if !viewModel.visibleOutcomes.isEmpty {
                hairlineDivider
                VStack(alignment: .leading, spacing: 8) {
                    Text("Outcomes")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)

                    ForEach(viewModel.visibleOutcomes) { outcome in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Circle()
                                .fill(statusColor(for: outcome.status))
                                .frame(width: 7, height: 7)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(outcome.text)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foreground.color)
                                Text(outcomeMetaLine(outcome))
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)

                            if let seq = outcome.latestSeq {
                                Button {
                                    viewModel.jumpToPost(seq: seq)
                                } label: {
                                    Text(ThreadBoardFormatting.seqLabel(seq))
                                        .font(GoatTokens.Typography.badge)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .goatTabularDigits()
                                        .goatMinTouchTarget()
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Jump to update \(seq)")
                            }
                        }
                    }

                    if !viewModel.isOutcomesExpanded && snapshot.outcomes.count > 3 {
                        Button {
                            viewModel.isOutcomesExpanded = true
                        } label: {
                            Text("Show all \(snapshot.outcomes.count) outcomes")
                                .font(GoatTokens.Typography.caption)
                                .fontWeight(.semibold)
                                .foregroundStyle(palette.foreground.color)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(GoatTokens.Layout.cardPadding)
            }

            if !viewModel.activeMembers.isEmpty {
                hairlineDivider
                VStack(alignment: .leading, spacing: 6) {
                    Text("Agents")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)

                    ForEach(viewModel.activeMembers) { member in
                        HStack(spacing: 8) {
                            Text(member.displayName)
                                .font(GoatTokens.Typography.caption)
                                .fontWeight(.medium)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            if let host = member.hostName, !host.isEmpty {
                                Text("@\(host)")
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 4)
                            HStack(spacing: 5) {
                                Circle()
                                    .fill(statusColor(for: member.status))
                                    .frame(width: 6, height: 6)
                                Text(member.status.displayLabel)
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                    }
                }
                .padding(GoatTokens.Layout.cardPadding)
            }
        }
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    /// Flat `16pt` card dedicated to active urgent escalations, surfaced immediately (`UX-STATE-01`).
    private func urgentEscalationsCard(snapshot: ThreadBoardSnapshot) -> some View {
        let escalations = viewModel.urgentEscalations
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.circle")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.danger.color)
                Text("Urgent escalations")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text("\(escalations.count)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.danger.color)
                    .goatTabularDigits()
                Spacer()
                if snapshot.canResolve && !snapshot.isReadOnly && escalations.count > 1 {
                    Button {
                        Task { _ = await viewModel.resolveAllUrgent() }
                    } label: {
                        Text("Resolve all")
                            .font(GoatTokens.Typography.caption)
                            .fontWeight(.semibold)
                            .foregroundStyle(palette.foreground.color)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .padding(.vertical, 10)

            ForEach(escalations) { item in
                hairlineDivider
                escalationRow(item, canResolve: snapshot.canResolve && !snapshot.isReadOnly)
            }
        }
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private func escalationRow(_ item: ThreadBoardPost, canResolve: Bool) -> some View {
        let isResolving = viewModel.resolvingPostIDs.contains(item.id)
        return HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(item.authorName)
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(ThreadBoardFormatting.seqLabel(item.seq))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                    Text(item.timestampLabel)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                if item.isExternalUntrusted {
                    Text("External content")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.warning.color)
                }
                Text(item.body)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if canResolve {
                // Borderless flat tonal capsule inside card (zero nested bordered boxes, PHIL-01).
                Button {
                    Task { _ = await viewModel.resolvePost(id: item.id) }
                } label: {
                    Text(isResolving ? "Resolving…" : "Resolve")
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 14)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(Capsule())
                        .contentShape(Rectangle())
                        .opacity(isResolving ? 0.45 : 1.0)
                }
                .buttonStyle(.plain)
                .disabled(isResolving)
                .fixedSize()
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    // MARK: - Filter Strip (`PHIL-05`: one filter chip grammar)

    private var filterStrip: some View {
        VStack(alignment: .leading, spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(ThreadBoardFilter.allCases) { filter in
                        GoatFilterChip(
                            filter.rawValue,
                            count: viewModel.count(for: filter),
                            isSelected: viewModel.selectedFilter == filter
                        ) {
                            viewModel.selectedFilter = filter
                        }
                    }
                }
            }

            if !viewModel.channelTabs.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(viewModel.channelTabs, id: \.self) { channel in
                            let selected = viewModel.selectedChannel == channel
                            Button {
                                viewModel.selectedChannel = channel
                            } label: {
                                Text(channel == "all" ? "All channels" : "#\(channel)")
                                    .font(GoatTokens.Typography.caption)
                                    .fontWeight(selected ? .semibold : .regular)
                                    .foregroundStyle(
                                        selected ? palette.foreground.color : palette.foregroundMuted.color
                                    )
                                    .padding(.horizontal, 10)
                                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(selected ? palette.rowSelected.color : Color.clear)
                                    .clipShape(Capsule())
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(selected ? .isSelected : [])
                        }
                    }
                }
            }
        }
    }

    // MARK: - Activity Feed (`16pt` clean flat card, zero nested boxes)

    @ViewBuilder
    private func activityFeedSection(snapshot: ThreadBoardSnapshot) -> some View {
        let posts = viewModel.filteredPosts
        if posts.isEmpty {
            GoatEmptyStateView(
                symbolName: "bubble.left.and.bubble.right",
                title: "No matching board posts",
                subtitle: "Try switching filters or post a new update to coordinate agents on this thread.",
                actionTitle: viewModel.selectedFilter != .all || viewModel.selectedChannel != "all"
                    ? "Show All Posts"
                    : nil,
                onAction: viewModel.selectedFilter != .all || viewModel.selectedChannel != "all"
                    ? { viewModel.clearFilters() }
                    : nil
            )
            .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        } else {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text("Activity")
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    Text("\(posts.count)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .padding(.horizontal, GoatTokens.Layout.cardPadding)
                .padding(.vertical, 10)

                ForEach(posts) { post in
                    hairlineDivider
                    boardPostRow(post, canResolve: snapshot.canResolve && !snapshot.isReadOnly)
                        .id(Self.postRowID(for: post.seq))
                }
            }
            .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        }
    }

    private func boardPostRow(_ post: ThreadBoardPost, canResolve: Bool) -> some View {
        let isHighlighted = viewModel.highlightedSeq == post.seq
        let isResolving = viewModel.resolvingPostIDs.contains(post.id)

        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: post.kind.sfSymbol)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(postIconColor(for: post))
                Text(post.authorName)
                    .font(GoatTokens.Typography.caption)
                    .fontWeight(.semibold)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(ThreadBoardFormatting.seqLabel(post.seq))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                if post.channel != "main" {
                    Text("#\(post.channel)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 4)
                Text(post.timestampLabel)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            if post.isExternalUntrusted {
                Text("External content")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.warning.color)
            }

            Text(post.body)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(
                    post.isResolved ? palette.foregroundMuted.color : palette.foreground.color
                )

            HStack(spacing: 10) {
                if post.isUrgent && !post.isResolved {
                    Text("Urgent")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.danger.color)
                } else if post.isResolved {
                    Text("Resolved")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else if post.isStaleAttention {
                    Text("Left or finished")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else if post.kind == .question {
                    Text("Needs you")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.attention.color)
                }

                if let replyToSeq = post.replyToSeq {
                    Button {
                        viewModel.jumpToPost(seq: replyToSeq)
                    } label: {
                        Text("Reply to \(ThreadBoardFormatting.seqLabel(replyToSeq))")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Jump to update \(replyToSeq)")
                }

                Spacer()

                if canResolve && post.needsAttention {
                    Button {
                        Task { _ = await viewModel.resolvePost(id: post.id) }
                    } label: {
                        Text(isResolving ? "Resolving…" : "Resolve")
                            .font(GoatTokens.Typography.caption)
                            .fontWeight(.semibold)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 8)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(isResolving)
                    .opacity(isResolving ? 0.45 : 1.0)
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .background(isHighlighted ? palette.rowSelected.color : Color.clear)
    }

    // MARK: - Post Composer Footer (Recipient Steering + Urgent Flag)

    private func composerFooter(isReadOnly: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if isReadOnly {
                Text("This board is read-only.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 6)
            } else {
                if !viewModel.activeMembers.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            recipientButton(label: "All agents", memberID: nil)
                            ForEach(viewModel.activeMembers) { member in
                                recipientButton(label: member.displayName, memberID: member.id)
                            }
                        }
                    }
                }

                HStack(spacing: 8) {
                    Button {
                        viewModel.draft.isUrgent.toggle()
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: viewModel.draft.isUrgent ? "exclamationmark.circle.fill" : "exclamationmark.circle")
                                .font(.system(size: 14, weight: .medium))
                            Text("Urgent")
                                .font(GoatTokens.Typography.badge)
                        }
                        .foregroundStyle(
                            viewModel.draft.isUrgent ? palette.danger.color : palette.foregroundMuted.color
                        )
                        .padding(.horizontal, 8)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Mark post urgent")
                    .accessibilityAddTraits(viewModel.draft.isUrgent ? .isSelected : [])

                    TextField("Post an update or instruction…", text: $viewModel.draft.body)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .textFieldStyle(.plain)
                        #if os(iOS)
                        .submitLabel(.send)
                        #endif
                        .onSubmit {
                            Task { _ = await viewModel.submitDraft() }
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .accessibilityLabel("Board message")

                    Button {
                        Task { _ = await viewModel.submitDraft() }
                    } label: {
                        ZStack {
                            Circle()
                                .fill(palette.primary.color.opacity(viewModel.canSubmitDraft ? 1.0 : 0.35))
                                .frame(width: 34, height: 34)
                            if viewModel.isPosting {
                                ProgressView()
                                    .tint(palette.primaryForeground.color)
                            } else {
                                Image(systemName: "arrow.up")
                                    .font(.system(size: 15, weight: .semibold))
                                    .foregroundStyle(palette.primaryForeground.color)
                            }
                        }
                        .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .disabled(!viewModel.canSubmitDraft)
                    .accessibilityLabel("Post to board")
                }
                .padding(.horizontal, 6)
                .goatCardStyle(palette, radius: GoatTokens.Radius.card)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }

    private func recipientButton(label: String, memberID: String?) -> some View {
        let selected = viewModel.draft.targetMemberID == memberID
        return Button {
            viewModel.draft.targetMemberID = memberID
        } label: {
            Text(label)
                .font(GoatTokens.Typography.badge)
                .fontWeight(selected ? .semibold : .regular)
                .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                .padding(.horizontal, 10)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(selected ? palette.rowSelected.color : Color.clear)
                .clipShape(Capsule())
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    // MARK: - Helpers

    private static func postRowID(for seq: Int) -> String {
        "board-post-\(seq)"
    }

    private var hairlineDivider: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
    }

    private func outcomeMetaLine(_ outcome: ThreadBoardOutcome) -> String {
        var parts = [outcome.status.displayLabel]
        if let channel = outcome.channel, !channel.isEmpty {
            parts.append("#\(channel)")
        }
        return parts.joined(separator: " · ")
    }

    /// Pure monochrome working/done/waiting dots; chromatic hue strictly reserved for `needsYou` (`PHIL-03`).
    private func statusColor(for status: ThreadBoardMemberStatus) -> Color {
        switch status {
        case .working:
            return palette.foreground.color
        case .needsYou:
            return palette.attention.color
        case .done, .waiting, .muted, .departed:
            return palette.iconMuted.color
        }
    }

    private func postIconColor(for post: ThreadBoardPost) -> Color {
        if post.isResolved {
            return palette.iconMuted.color
        }
        if post.isUrgent || post.kind == .urgent {
            return palette.danger.color
        }
        if post.kind == .question && !post.isStaleAttention {
            return palette.attention.color
        }
        return palette.iconMuted.color
    }
}
