import SwiftUI

/// Direct-child row views and semantic styling helpers for `ThreadBoardScreenView`.
extension ThreadBoardScreenView {
    func goalSlice(_ goal: ThreadBoardGoal) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(GoatL10n.sourceText("Goal", locale: effectiveLocale))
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

    func overviewSectionHeader(title: String, count: Int) -> some View {
        HStack(spacing: 6) {
            Text(title)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
            if count > 1 {
                Text("\(count)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Spacer(minLength: 4)
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.top, GoatTokens.Layout.cardPadding)
        .padding(.bottom, 6)
    }

    func agentsSectionHeader(totalCount: Int) -> some View {
        HStack(spacing: 6) {
            Text(GoatL10n.sourceText("Agents", locale: effectiveLocale))
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
            Text("\(totalCount)")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
            Spacer(minLength: 4)
            if let liveWork = viewModel.liveWork {
                Button { liveWork.toggle() } label: {
                    Text(liveWork.isManaging ? GoatL10n.sourceText("Done", locale: effectiveLocale) : GoatL10n.sourceText("Manage live work", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(liveWork.isManaging ? GoatL10n.sourceText("Done managing live work", locale: effectiveLocale) : GoatL10n.sourceText("Manage live work", locale: effectiveLocale))
            }
            if viewModel.isMembersExpanded {
                Button {
                    viewModel.collapseMembers()
                } label: {
                    Text(GoatL10n.sourceText("Show fewer", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(
                            minWidth: GoatTokens.Layout.minTouchTarget,
                            minHeight: GoatTokens.Layout.minTouchTarget,
                            alignment: .trailing
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.top, viewModel.isMembersExpanded || viewModel.liveWork != nil ? 4 : GoatTokens.Layout.cardPadding)
        .padding(.bottom, viewModel.isMembersExpanded || viewModel.liveWork != nil ? 0 : 6)
    }

    func outcomeRow(
        _ outcome: ThreadBoardOutcome,
        isFirstInGroup: Bool,
        isLastInGroup: Bool
    ) -> some View {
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
                .accessibilityLabel(GoatL10n.sourceText("Jump to update \(seq)", locale: effectiveLocale))
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.top, isFirstInGroup ? 2 : 4)
        .padding(.bottom, isLastInGroup ? GoatTokens.Layout.cardPadding : 4)
    }

    func memberRow(_ member: ThreadBoardMember, isLastInGroup: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            memberSummary(member)
            if let liveWork = viewModel.liveWork, liveWork.isManaging {
                ThreadBoardLiveWorkSection(member: member, model: liveWork)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.top, 3)
        .padding(.bottom, isLastInGroup ? GoatTokens.Layout.cardPadding : 3)
    }

    private func memberSummary(_ member: ThreadBoardMember) -> some View {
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
                Text(member.status.displayLabel(locale: effectiveLocale))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    func membersDisclosureRow(
        visibleCount: Int,
        totalCount: Int,
        remainingCount: Int
    ) -> some View {
        HStack(spacing: 12) {
            if remainingCount <= ThreadBoardViewModel.memberPageSize {
                Button {
                    viewModel.showAllMembers()
                } label: {
                    Text(GoatL10n.sourceText("Show all \(totalCount) members", locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                        .goatTabularDigits()
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            } else {
                Button {
                    viewModel.loadMoreMembers()
                } label: {
                    Text(GoatL10n.sourceText("Show more members (\(visibleCount) of \(totalCount))", locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                        .goatTabularDigits()
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Button {
                    viewModel.showAllMembers()
                } label: {
                    Text(GoatL10n.sourceText("Show all \(totalCount)", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.bottom, 6)
    }

    /// Items whose authors finished or left, closed by default (RN MobileBoardAttention.tsx).
    @ViewBuilder
    func staleAttentionLazySlices(snapshot: ThreadBoardSnapshot, addTopGap: Bool) -> some View {
        let items = viewModel.staleAttention
        let isExpanded = viewModel.isStaleAttentionExpanded
        let canResolve = snapshot.canResolve && !snapshot.isReadOnly

        HStack(spacing: 8) {
            Button {
                viewModel.isStaleAttentionExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 14)
                    Text(ThreadBoardL10n.finishedTitle(locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text("\(items.count)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                    Spacer(minLength: 4)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(isExpanded ? .isSelected : [])

            if canResolve {
                Button {
                    Task { _ = await viewModel.clearStaleAttention() }
                } label: {
                    Text(
                        viewModel.isClearingStaleAttention
                            ? ThreadBoardL10n.clearing(locale: effectiveLocale)
                            : ThreadBoardL10n.clearAll(locale: effectiveLocale)
                    )
                    .font(GoatTokens.Typography.caption)
                    .fontWeight(.semibold)
                    .foregroundStyle(palette.foreground.color)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(viewModel.isClearingStaleAttention)
                .opacity(viewModel.isClearingStaleAttention ? 0.45 : 1)
                .accessibilityLabel(ThreadBoardL10n.clearAllLabel(items.count, locale: effectiveLocale))
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .threadBoardCardSlice(isExpanded ? .top : .single, palette: palette, showTopHairline: false)
        .padding(.top, addTopGap ? GoatTokens.Layout.sectionSpacing : 0)

        if isExpanded {
            let lastID = items.last?.id
            ForEach(items) { item in
                escalationRow(item, canResolve: canResolve)
                    .threadBoardCardSlice(item.id == lastID ? .bottom : .middle, palette: palette, showTopHairline: true)
            }
        }
    }

    func escalationRow(_ item: ThreadBoardPost, canResolve: Bool) -> some View {
        let isResolving = viewModel.resolvingPostIDs.contains(item.id)
        return HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(ThreadBoardL10n.author(of: item, locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(ThreadBoardFormatting.seqLabel(item.seq))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                    Text(ThreadBoardL10n.time(of: item, locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                if item.isExternalUntrusted {
                    Text(GoatL10n.sourceText("External content", locale: effectiveLocale))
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
                    Text(isResolving ? GoatL10n.sourceText("Resolving…", locale: effectiveLocale) : GoatL10n.sourceText("Resolve", locale: effectiveLocale))
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 14)
                        .frame(
                            minWidth: GoatTokens.Layout.minTouchTarget,
                            minHeight: GoatTokens.Layout.minTouchTarget
                        )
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

    func boardPostRow(_ post: ThreadBoardPost, canResolve: Bool) -> some View {
        let isResolving = viewModel.resolvingPostIDs.contains(post.id)

        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: post.kind.sfSymbol)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(postIconColor(for: post))
                Text(ThreadBoardL10n.author(of: post, locale: effectiveLocale))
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
                Text(ThreadBoardL10n.time(of: post, locale: effectiveLocale))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
                    .fixedSize()
            }

            if post.isExternalUntrusted {
                Text(GoatL10n.sourceText("External content", locale: effectiveLocale))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.warning.color)
            }

            Text(post.body)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(
                    post.isResolved ? palette.foregroundMuted.color : palette.foreground.color
                )

            HStack(spacing: 10) {
                if post.isUrgent && !post.isResolved && !post.isStaleAttention {
                    Text(GoatL10n.sourceText("Urgent", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.danger.color)
                } else if post.isResolved {
                    Text(GoatL10n.sourceText("Resolved", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else if post.isStaleAttention {
                    Text(GoatL10n.sourceText("Left or finished", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else if post.kind == .question {
                    Text(GoatL10n.sourceText("Needs you", locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.attention.color)
                }

                if let replyToSeq = post.replyToSeq {
                    Button {
                        viewModel.jumpToPost(seq: replyToSeq)
                    } label: {
                        Text(ThreadBoardL10n.replyTo(replyToSeq, locale: effectiveLocale))
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .frame(
                                minWidth: GoatTokens.Layout.minTouchTarget,
                                minHeight: GoatTokens.Layout.minTouchTarget
                            )
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(ThreadBoardL10n.jumpTo(replyToSeq, locale: effectiveLocale))
                } else if post.replyToEventID != nil {
                    Text(ThreadBoardL10n.replyUnavailable(locale: effectiveLocale))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }

                Spacer()

                if canResolve && post.needsAttention {
                    Button {
                        Task { _ = await viewModel.resolvePost(id: post.id) }
                    } label: {
                        Text(isResolving ? GoatL10n.sourceText("Resolving…", locale: effectiveLocale) : GoatL10n.sourceText("Resolve", locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .fontWeight(.semibold)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 8)
                            .frame(
                                minWidth: GoatTokens.Layout.minTouchTarget,
                                minHeight: GoatTokens.Layout.minTouchTarget
                            )
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(isResolving)
                    .opacity(isResolving ? 0.45 : 1.0)
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    // MARK: - Helpers

    func outcomeMetaLine(_ outcome: ThreadBoardOutcome) -> String {
        var parts = [outcome.status.displayLabel(locale: effectiveLocale)]
        if let channel = outcome.channel, !channel.isEmpty {
            parts.append("#\(channel)")
        }
        return parts.joined(separator: " · ")
    }

    /// Pure monochrome working/done/waiting dots; chromatic hue strictly reserved for `needsYou` (`PHIL-03`).
    func statusColor(for status: ThreadBoardMemberStatus) -> Color {
        switch status {
        case .working:
            return palette.foreground.color
        case .needsYou:
            return palette.attention.color
        case .done, .waiting, .muted, .departed:
            return palette.iconMuted.color
        }
    }

    func postIconColor(for post: ThreadBoardPost) -> Color {
        if post.isResolved || post.isStaleAttention {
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
