import SwiftUI

/// Direct-child row views and semantic styling helpers for `ThreadBoardScreenView`.
extension ThreadBoardScreenView {
    func goalSlice(_ goal: ThreadBoardGoal) -> some View {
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
            Text("Agents")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
            Text("\(totalCount)")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
            Spacer(minLength: 4)
            if let liveWork = viewModel.liveWork {
                Button { liveWork.toggle() } label: {
                    Text(liveWork.isManaging ? "Done" : "Manage live work")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(liveWork.isManaging ? "Done managing live work" : "Manage live work")
            }
            if viewModel.isMembersExpanded {
                Button {
                    viewModel.collapseMembers()
                } label: {
                    Text("Show fewer")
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
                .accessibilityLabel("Jump to update \(seq)")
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
                Text(member.status.displayLabel)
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
                    Text("Show all \(totalCount) members")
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
                    Text("Show more members (\(visibleCount) of \(totalCount))")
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
                    Text("Show all \(totalCount)")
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

    func escalationRow(_ item: ThreadBoardPost, canResolve: Bool) -> some View {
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
                            .frame(
                                minWidth: GoatTokens.Layout.minTouchTarget,
                                minHeight: GoatTokens.Layout.minTouchTarget
                            )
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
        var parts = [outcome.status.displayLabel]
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
