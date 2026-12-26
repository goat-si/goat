import SwiftUI

/// Recessed Precision multi-agent Thread Board screen matching RN `apps/mobile/src/features/board/**`.
///
/// Design invariants (`DESIGN.md` §1.3 `PHIL-01..07`, §10.2):
/// - Recessed floor (`palette.screen`) beneath clean flat `24pt` inset-grouped summary card and
///   `16pt` sibling feed cards with `0.5pt` hairline internal dividers — ZERO nested bordered boxes
///   or pill-in-pill chrome (`PHIL-01`, `INV-03`).
/// - Data before lists (`PHIL-07`): Goal, active agent summary, and urgent escalations sit cleanly
///   above the filtered activity stream.
/// - Performance (`Build 19 P0`): `ScrollView` hosts ONE direct-child `LazyVStack` (zero outer
///   eager `VStack` containers over members, outcomes, escalations, or posts) with member roster
///   windowing and activity pagination so 300-member / 1,000-post boards stay responsive and flat
///   in memory.
/// - Pure monochrome chrome (`PHIL-03`), chromatic hue strictly restricted to semantic Urgent/Needs-you
///   signals, `External content` warning shown on untrusted posts, and `>= 44x44pt` touch targets on
///   every interactive control.
public struct ThreadBoardScreenView: View {
    @Environment(\.goatPalette) var palette
    @Environment(\.locale) private var locale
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
                ThreadBoardComposerFooterView(viewModel: viewModel, isReadOnly: snapshot.isReadOnly)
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
            // RN's sheet header is the word Board and Close board only (`MobileBoardSheet.tsx:79-88`).
            Text(GoatL10n.sourceText("Board", locale: effectiveLocale))
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)

            if let onClose {
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Close board", locale: effectiveLocale))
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
            .accessibilityLabel(GoatL10n.sourceText("Dismiss board error", locale: effectiveLocale))
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 4)
    }

    // MARK: - Body (Single Direct-Child LazyVStack inside ScrollView)

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading board", locale: effectiveLocale), rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                symbolName: "rectangle.3.group",
                title: GoatL10n.sourceText("Board unavailable", locale: effectiveLocale),
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snapshot):
            let hasOverview = snapshot.goal != nil || !viewModel.visibleOutcomes.isEmpty || !viewModel.activeMembers.isEmpty
            let hasEscalations = !viewModel.urgentEscalations.isEmpty
            let hasStale = !viewModel.staleAttention.isEmpty
            ScrollViewReader { scrollProxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        if hasOverview {
                            overviewLazySlices(snapshot: snapshot)
                        }

                        if hasEscalations {
                            urgentEscalationsLazySlices(
                                snapshot: snapshot,
                                addTopGap: hasOverview
                            )
                        }

                        if hasStale {
                            staleAttentionLazySlices(
                                snapshot: snapshot,
                                addTopGap: hasOverview || hasEscalations
                            )
                        }

                        filterStrip
                            .padding(.top, (hasOverview || hasEscalations || hasStale) ? GoatTokens.Layout.sectionSpacing : 0)

                        activityFeedLazySlices(snapshot: snapshot)
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.vertical, 12)
                }
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: viewModel.jumpNonce) { _, _ in
                    guard let targetSeq = viewModel.highlightedSeq else { return }
                    let targetID = Self.postRowID(for: targetSeq)
                    Task { @MainActor in
                        await Task.yield()
                        scrollProxy.scrollTo(targetID, anchor: .center)
                    }
                }
            }
        }
    }

    // MARK: - Overview Card Direct Lazy Slices (`24pt` inset-grouped card, zero eager wrappers)

    @ViewBuilder
    private func overviewLazySlices(snapshot: ThreadBoardSnapshot) -> some View {
        let outcomes = viewModel.visibleOutcomes
        let showExpandOutcomes = !viewModel.isOutcomesExpanded
            && snapshot.outcomes.count > ThreadBoardViewModel.defaultVisibleOutcomeLimit
        let members = viewModel.visibleMembers
        let showExpandMembers = viewModel.hasMoreMembers

        let hasGoal = snapshot.goal != nil
        let hasOutcomes = !outcomes.isEmpty
        let hasMembers = !members.isEmpty

        let totalSlices =
            (hasGoal ? 1 : 0)
            + (hasOutcomes ? (1 + outcomes.count + (showExpandOutcomes ? 1 : 0)) : 0)
            + (hasMembers ? (1 + members.count + (showExpandMembers ? 1 : 0)) : 0)

        let outcomesStart = hasGoal ? 1 : 0
        let membersStart = outcomesStart + (hasOutcomes ? (1 + outcomes.count + (showExpandOutcomes ? 1 : 0)) : 0)
        let cardRadius = GoatTokens.Radius.pairingCard

        if let goal = snapshot.goal {
            goalSlice(goal)
                .threadBoardCardSlice(
                    .forIndex(0, count: totalSlices),
                    palette: palette,
                    radius: cardRadius,
                    showTopHairline: false
                )
        }

        if hasOutcomes {
            overviewSectionHeader(title: GoatL10n.sourceText("Outcomes", locale: effectiveLocale), count: snapshot.outcomes.count)
                .threadBoardCardSlice(
                    .forIndex(outcomesStart, count: totalSlices),
                    palette: palette,
                    radius: cardRadius,
                    showTopHairline: outcomesStart > 0
                )

            let firstOutcomeID = outcomes.first?.id
            let lastOutcomeID = outcomes.last?.id
            let outcomesTerminateCard = !showExpandOutcomes && !hasMembers
            ForEach(outcomes) { outcome in
                let isFirst = outcome.id == firstOutcomeID
                let isLast = outcome.id == lastOutcomeID
                let slicePosition: ThreadBoardCardSlicePosition =
                    (isLast && outcomesTerminateCard) ? .bottom : .middle
                outcomeRow(outcome, isFirstInGroup: isFirst, isLastInGroup: isLast && !showExpandOutcomes)
                    .threadBoardCardSlice(
                        slicePosition,
                        palette: palette,
                        radius: cardRadius,
                        showTopHairline: false
                    )
            }

            if showExpandOutcomes {
                Button {
                    viewModel.isOutcomesExpanded = true
                } label: {
                    Text(GoatL10n.sourceText("Show all \(snapshot.outcomes.count) outcomes", locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.horizontal, GoatTokens.Layout.cardPadding)
                .padding(.bottom, 6)
                .threadBoardCardSlice(
                    .forIndex(outcomesStart + 1 + outcomes.count, count: totalSlices),
                    palette: palette,
                    radius: cardRadius,
                    showTopHairline: false
                )
            }
        }

        if hasMembers {
            agentsSectionHeader(totalCount: viewModel.activeMembers.count)
                .threadBoardCardSlice(
                    .forIndex(membersStart, count: totalSlices),
                    palette: palette,
                    radius: cardRadius,
                    showTopHairline: membersStart > 0
                )

            let lastMemberID = members.last?.id
            ForEach(members) { member in
                let isLast = member.id == lastMemberID
                let slicePosition: ThreadBoardCardSlicePosition =
                    (isLast && !showExpandMembers) ? .bottom : .middle
                memberRow(member, isLastInGroup: isLast && !showExpandMembers)
                    .threadBoardCardSlice(
                        slicePosition,
                        palette: palette,
                        radius: cardRadius,
                        showTopHairline: false
                    )
            }

            if showExpandMembers {
                membersDisclosureRow(
                    visibleCount: members.count,
                    totalCount: viewModel.activeMembers.count,
                    remainingCount: viewModel.hiddenMemberCount
                )
                .threadBoardCardSlice(
                    .forIndex(membersStart + 1 + members.count, count: totalSlices),
                    palette: palette,
                    radius: cardRadius,
                    showTopHairline: false
                )
            }
        }
    }

    // MARK: - Urgent Escalations Direct Lazy Slices (`16pt` flat card)

    @ViewBuilder
    private func urgentEscalationsLazySlices(
        snapshot: ThreadBoardSnapshot,
        addTopGap: Bool
    ) -> some View {
        let escalations = viewModel.urgentEscalations
        let totalSlices = 1 + escalations.count

        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.danger.color)
            Text(GoatL10n.sourceText("Urgent escalations", locale: effectiveLocale))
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
                    Text(GoatL10n.sourceText("Resolve all", locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                        .frame(
                            minWidth: GoatTokens.Layout.minTouchTarget,
                            minHeight: GoatTokens.Layout.minTouchTarget
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.vertical, 10)
        .threadBoardCardSlice(.forIndex(0, count: totalSlices), palette: palette, showTopHairline: false)
        .padding(.top, addTopGap ? GoatTokens.Layout.sectionSpacing : 0)

        let lastEscalationID = escalations.last?.id
        ForEach(escalations) { item in
            let slicePosition: ThreadBoardCardSlicePosition =
                item.id == lastEscalationID ? .bottom : .middle
            escalationRow(item, canResolve: snapshot.canResolve && !snapshot.isReadOnly)
                .threadBoardCardSlice(
                    slicePosition,
                    palette: palette,
                    showTopHairline: true
                )
        }
    }

    var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    // MARK: - Filter Strip (`PHIL-05`: one filter chip grammar)

    private var filterStrip: some View {
        VStack(alignment: .leading, spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(ThreadBoardFilter.allCases) { filter in
                        GoatFilterChip(
                            filter.title(locale: effectiveLocale),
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
                    LazyHStack(spacing: 6) {
                        ForEach(viewModel.channelTabs, id: \.self) { channel in
                            let selected = viewModel.selectedChannel == channel
                            Button {
                                viewModel.selectedChannel = channel
                            } label: {
                                Text(channel == "all" ? GoatL10n.sourceText("All channels", locale: effectiveLocale) : "#\(channel)")
                                    .font(GoatTokens.Typography.caption)
                                    .fontWeight(selected ? .semibold : .regular)
                                    .foregroundStyle(
                                        selected ? palette.foreground.color : palette.foregroundMuted.color
                                    )
                                    .padding(.horizontal, 10)
                                    .frame(
                                        minWidth: GoatTokens.Layout.minTouchTarget,
                                        minHeight: GoatTokens.Layout.minTouchTarget
                                    )
                                    .background(selected ? palette.rowSelected.color : Color.clear)
                                    .clipShape(Capsule())
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(selected ? .isSelected : [])
                        }
                    }
                }
                .frame(height: GoatTokens.Layout.minTouchTarget)
            }
        }
    }

    // MARK: - Activity Feed Direct Lazy Slices (`16pt` clean flat card, paginated latest window)

    @ViewBuilder
    private func activityFeedLazySlices(snapshot: ThreadBoardSnapshot) -> some View {
        let posts = viewModel.visiblePosts
        let totalFilteredCount = viewModel.filteredPosts.count
        if posts.isEmpty {
            GoatEmptyStateView(
                symbolName: "bubble.left.and.bubble.right",
                title: GoatL10n.sourceText("No matching board posts", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Try switching filters or post a new update to coordinate agents on this thread.", locale: effectiveLocale),
                actionTitle: viewModel.selectedFilter != .all || viewModel.selectedChannel != "all"
                    ? GoatL10n.sourceText("Show All Posts", locale: effectiveLocale)
                    : nil,
                onAction: viewModel.selectedFilter != .all || viewModel.selectedChannel != "all"
                    ? { viewModel.clearFilters() }
                    : nil
            )
            .goatCardStyle(palette, radius: GoatTokens.Radius.card)
            .padding(.top, GoatTokens.Layout.sectionSpacing)
        } else {
            let showLoadEarlier = viewModel.hasEarlierPosts
            let totalSlices = 1 + (showLoadEarlier ? 1 : 0) + posts.count

            HStack {
                Text(GoatL10n.sourceText("Activity", locale: effectiveLocale))
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(
                    showLoadEarlier
                        ? GoatL10n.sourceTextInContext("count", "\(posts.count) of \(totalFilteredCount)", locale: effectiveLocale)
                        : "\(totalFilteredCount)"
                )
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
            }
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .padding(.vertical, 10)
            .threadBoardCardSlice(.forIndex(0, count: totalSlices), palette: palette, showTopHairline: false)
            .padding(.top, GoatTokens.Layout.sectionSpacing)

            if showLoadEarlier {
                Button {
                    viewModel.loadEarlierPosts()
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.up.circle")
                            .font(.system(size: 14, weight: .medium))
                        Text(GoatL10n.sourceText("Load earlier updates (\(viewModel.hiddenEarlierPostCount) earlier)", locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .fontWeight(.semibold)
                            .goatTabularDigits()
                    }
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .center)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.horizontal, GoatTokens.Layout.cardPadding)
                .threadBoardCardSlice(.forIndex(1, count: totalSlices), palette: palette, showTopHairline: true)
            }

            let lastPostID = posts.last?.id
            ForEach(posts) { post in
                let isHighlighted = viewModel.highlightedSeq == post.seq
                let slicePosition: ThreadBoardCardSlicePosition =
                    post.id == lastPostID ? .bottom : .middle
                boardPostRow(post, canResolve: snapshot.canResolve && !snapshot.isReadOnly)
                    .threadBoardCardSlice(
                        slicePosition,
                        palette: palette,
                        backgroundColor: isHighlighted ? palette.rowSelected.color : nil,
                        showTopHairline: true
                    )
                    .id(Self.postRowID(for: post.seq))
            }
        }
    }

    private static func postRowID(for seq: Int) -> String {
        "board-post-\(seq)"
    }
}
