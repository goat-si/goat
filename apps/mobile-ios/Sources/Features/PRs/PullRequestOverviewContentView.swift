import SwiftUI

/// Fence-aware Pull Request description segmenter (`P0-03`).
/// Keeps Markdown blocks intact (tables, fenced code blocks, Korean CJK emphasis) while extracting
/// interactive `- [ ]` / `- [x]` task items strictly OUTSIDE fenced code blocks with exact source line indices.
public enum PullRequestMarkdownDescriptionParser {
    public enum Segment: Sendable, Equatable {
        case markdown(String)
        case taskItem(lineIndex: Int, checked: Bool, label: String)
    }

    public static func parse(_ body: String) -> [Segment] {
        guard !body.isEmpty else { return [] }
        let normalized = body.replacingOccurrences(of: "\r\n", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var segments: [Segment] = []
        var buffer: [String] = []
        var openFenceChar: Character?
        var openFenceLen: Int = 0

        func flushBuffer() {
            let chunk = buffer.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !chunk.isEmpty {
                segments.append(.markdown(chunk))
            }
            buffer.removeAll(keepingCapacity: true)
        }

        for (index, line) in lines.enumerated() {
            if let fenceChar = openFenceChar {
                buffer.append(line)
                if MarkdownBlockParser.isClosingFence(line, char: fenceChar, minLength: openFenceLen) {
                    openFenceChar = nil
                    openFenceLen = 0
                }
                continue
            }
            if let fence = MarkdownBlockParser.parseOpeningFence(line) {
                openFenceChar = fence.char
                openFenceLen = fence.length
                buffer.append(line)
                continue
            }
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("- [ ] ") || trimmed.hasPrefix("- [x] ") || trimmed.hasPrefix("- [X] ") {
                flushBuffer()
                let checked = trimmed.hasPrefix("- [x] ") || trimmed.hasPrefix("- [X] ")
                segments.append(.taskItem(lineIndex: index, checked: checked, label: String(trimmed.dropFirst(6))))
            } else {
                buffer.append(line)
            }
        }
        flushBuffer()
        return segments
    }
}

/// Non-scrolling Overview tab body for `PullRequestDetailView`.
/// Kept free of `ScrollView` so `ImageRenderer` snapshot tests can render it directly.
public struct PullRequestOverviewContentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var environmentLocale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let viewModel: PullRequestDetailViewModel
    public let showsIdentity: Bool

    @State private var isStackExpanded = false
    @State private var isChecksExpanded = false
    @State private var isReviewersExpanded = false
    @State private var isDescriptionExpanded = false
    @State private var activeCheckLogItem: PrCheckRunItem?

    public init(viewModel: PullRequestDetailViewModel, showsIdentity: Bool = true) {
        self.viewModel = viewModel
        self.showsIdentity = showsIdentity
        _isChecksExpanded = State(initialValue: viewModel.link.anchor == .checks)
    }

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    private var canDrawDraftThread: Bool { PullRequestThreadNavigationHelper.canDrawDraft(navigator: navigator) }

    /// Prompted overview agent actions ("Fix failing checks", "Resolve conflicts") require a destination that
    /// carries the task prompt (draft thread today, or existing-thread composer draft injection once #6567 lands).
    private var canDrawAgentAction: Bool { viewModel.isConnected && canDrawDraftThread }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if let detail = viewModel.detail {
                if showsIdentity { PullRequestIdentityHeaderView(viewModel: viewModel) }
                if let stack = viewModel.stack, !stack.layers.isEmpty { stackCard(stack, entry: detail.entry) }
                statusAndMergeGroup(detail); PullRequestCandidateMetadataCard(viewModel: viewModel, detail: detail); labelsSection(detail)
                descriptionSection(detail).opensForgeLinks(from: viewModel.target, coordinator: viewModel.coordinator)
                changedFilesSection(detail)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(PullRequestForgeConfirmationModifier(viewModel: viewModel, locale: locale))
        .sheet(item: $activeCheckLogItem) { check in
            PullRequestCheckLogSheetView(
                target: viewModel.target,
                check: check,
                providerName: viewModel.detail?.entry.providerName ?? "GitHub",
                loader: viewModel.coordinator.client,
                onOpenExternal: { openURL($0) }
            )
        }
    }

    // MARK: - 1. Stack Card

    private func stackCard(_ stack: PullRequestStackRecord, entry: PullRequestListEntry) -> some View {
        let current = stack.layers.first(where: \.isCurrent)
        let pos = current?.position ?? entry.stack?.position ?? 1
        let total = current?.total ?? entry.stack?.total ?? stack.layers.count

        return VStack(alignment: .leading, spacing: 0) {
            Button { isStackExpanded.toggle() } label: {
                HStack(spacing: 10) {
                    Image(systemName: "square.stack.3d.up").font(.system(size: 15, weight: .medium)).foregroundStyle(palette.icon.color).accessibilityHidden(true)
                    Text(ForgeText.stackTitle.string(locale)).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 4)
                    Text(PullRequestNumberFormatting.stackPositionSummary(position: pos, total: total)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                    Image(systemName: isStackExpanded ? "chevron.up" : "chevron.down").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                }
                .padding(GoatTokens.Layout.cardPadding).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(PullRequestNumberFormatting.stackHeaderAccessibilityLabel(position: pos, total: total, isFresh: viewModel.isStackLoaded && viewModel.stackLoadError == nil && stack.isFresh))
            .accessibilityValue(PullRequestNumberFormatting.stackHeaderAccessibilityValue(isExpanded: isStackExpanded))

            if isStackExpanded {
                hairline
                ForEach(Array(stack.layers.enumerated()), id: \.element.id) { index, layer in
                    if index > 0 { hairline }
                    let label = PullRequestNumberFormatting.stackLayerAccessibilityLabel(title: layer.title, headBranch: layer.headBranch, number: layer.number, position: index + 1, total: stack.layers.count, state: layer.state, isDraft: layer.isDraft, isCurrent: layer.isCurrent)
                    let row = HStack(spacing: 10) {
                        PullRequestStatusGlyphView(state: layer.state, isDraft: layer.isDraft, size: 14)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(PullRequestNumberFormatting.stackLayerPrimaryTitle(title: layer.title, headBranch: layer.headBranch)).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                            Text(PullRequestNumberFormatting.stackLayerDetail(number: layer.number, position: index + 1, total: stack.layers.count)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits().lineLimit(1)
                        }
                        Spacer(minLength: 4)
                        if layer.isCurrent {
                            Text(ForgeText.current.string(locale)).font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color).padding(.horizontal, 8).padding(.vertical, 3).background(palette.groupedCard.color).clipShape(Capsule())
                        } else {
                            Text(PullRequestNumberFormatting.stackLayerStatusLabel(state: layer.state, isDraft: layer.isDraft)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                        }
                    }.padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.vertical, 10).background(layer.isCurrent ? palette.rowSelected.color : Color.clear).contentShape(Rectangle())
                    if layer.isCurrent {
                        row.accessibilityElement(children: .ignore).accessibilityLabel(label)
                    } else {
                        Button { navigator?.navigate(.pullRequest(environmentId: viewModel.target.environmentId, projectId: layer.projectId, repository: layer.repository, number: layer.number, host: viewModel.target.host)) } label: { row }.buttonStyle(.plain).accessibilityLabel(label)
                    }
                }
                hairline
                Text(ForgeText.stackHint.format(locale, stack.baseBranch))
                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.vertical, 10)
            }
        }
        .goatCardStyle(palette)
    }

    // MARK: - 2. Status & Merge Card Group

    private func statusAndMergeGroup(_ detail: PullRequestDetailRecord) -> some View {
        let isOpen = detail.entry.state == .open || detail.entry.state == .draft
        let hasFailingCheck = detail.checks.contains { $0.conclusion == .failure || $0.conclusion == .cancelled }
        let fixChecksHandler: (() -> Void)? = (isOpen && hasFailingCheck && canDrawAgentAction) ? {
            launchAgentAction(prompt: "Fix failing checks on \(detail.entry.changeRequestSingular) #\(viewModel.target.number) in \(viewModel.target.repository).")
        } : nil

        let checkLogHandler: ((PrCheckRunItem) -> Void)? = (viewModel.coordinator.client.underlying is any PullRequestCheckLogLoading)
            ? { check in activeCheckLogItem = check }
            : nil

        return VStack(alignment: .leading, spacing: 0) {
            PullRequestChecksRow(
                checks: detail.checks, rollupState: detail.entry.checksState,
                checksUrl: detail.checksUrl ?? detail.entry.url, providerName: detail.entry.providerName,
                canApproveWorkflows: detail.capabilities.canApproveWorkflows && viewModel.canWrite,
                isExpanded: $isChecksExpanded,
                onApproveWorkflows: { viewModel.requestConfirmation(for: .approveWorkflows) },
                onOpenChecks: { openURL($0) },
                onFixFailingChecks: fixChecksHandler,
                onViewCheckLog: checkLogHandler,
                onRerunFailedChecks: isOpen && hasFailingCheck && viewModel.canWrite && !detail.entry.headSha.isEmpty && !viewModel.isPerformingAction
                    ? { Task { await viewModel.rerunFailedChecks(locale: locale) } } : nil,
                onRerunAllChecks: viewModel.canPerform(.rerunAllChecks) && !viewModel.isPerformingAction
                    ? { viewModel.requestForgeAction(.rerunAllChecks, locale: locale) } : nil
            )
            .id(PullRequestLinkState.checksID)
            hairline; reviewersRow(detail); hairline; branchRow(detail); hairline
            PullRequestMergeQueueRow(viewModel: viewModel, locale: locale)
            mergeSplitRow(detail)
        }
        .goatCardStyle(palette)
    }

    private func reviewersRow(_ detail: PullRequestDetailRecord) -> some View {
        let reviewers = detail.reviewers
        let approved = reviewers.filter { $0.reviewState == "APPROVED" }.count
        let changes = reviewers.filter { $0.reviewState == "CHANGES_REQUESTED" }.count
        let pending = reviewers.filter { $0.isRequested && $0.reviewState == nil }.count
        let isOpen = detail.entry.state == .open || detail.entry.state == .draft
        let canRequest = viewModel.canWrite && detail.capabilities.requestReviewers && isOpen
        let summary = changes > 0 ? ForgeText.reviewersChanges.format(locale, "\(changes)") : (approved > 0 ? ForgeText.reviewersApproved.format(locale, "\(approved)") : (pending > 0 ? ForgeText.reviewersRequested.format(locale, "\(pending)") : ForgeText.noReviewers.string(locale)))

        return VStack(alignment: .leading, spacing: 0) {
            Button { isReviewersExpanded.toggle() } label: {
                HStack(spacing: 10) {
                    Image(systemName: "person.2").font(.system(size: 15, weight: .medium)).foregroundStyle(palette.icon.color)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(ForgeText.reviewers.string(locale)).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                        Text(summary).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer(minLength: 4)
                    Image(systemName: isReviewersExpanded ? "chevron.up" : "chevron.down").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                }
                .padding(GoatTokens.Layout.cardPadding).contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isReviewersExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(reviewers) { reviewer in
                        HStack(spacing: 8) {
                            PullRequestAvatarView(login: reviewer.login, avatarUrl: reviewer.avatarUrl, size: 24)
                            Text(reviewer.name ?? reviewer.login).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                            Spacer(minLength: 4)
                            if reviewer.isOutdated {
                                Text(ForgeText.outdated.string(locale)).font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color)
                                    .padding(.horizontal, 6).padding(.vertical, 2).background(palette.groupedCard.color).clipShape(Capsule())
                            }
                            reviewerVerdictPill(reviewer)
                        }
                    }
                    if canRequest {
                        GoatSecondaryButton(ForgeText.requestReview.string(locale), systemImage: "person.badge.plus", isFullWidth: true) { navigator?.navigate(.pullRequestReviewers(viewModel.target)) }.padding(.top, 4)
                    } else if let url = URL(string: detail.entry.url) {
                        GoatSecondaryButton(ForgeText.viewReviewersOn.format(locale, detail.entry.providerName), systemImage: "arrow.up.right", isFullWidth: true) { openURL(url) }.padding(.top, 4)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.bottom, GoatTokens.Layout.cardPadding)
            }
        }
    }

    private func reviewerVerdictPill(_ reviewer: PullRequestReviewerEntry) -> some View {
        let visual: (String, Color) = switch reviewer.reviewState?.uppercased() {
        case "APPROVED": (ForgeText.verdictApproved.string(locale), palette.statusOnline.color)
        case "CHANGES_REQUESTED": (ForgeText.verdictChanges.string(locale), palette.danger.color)
        case "COMMENTED": (ForgeText.verdictCommented.string(locale), palette.foregroundMuted.color)
        default: (reviewer.isRequested ? ForgeText.requested.string(locale) : ForgeText.verdictPending.string(locale), palette.foregroundMuted.color)
        }
        return Text(visual.0).font(GoatTokens.Typography.badge).foregroundStyle(visual.1)
    }

    private func branchRow(_ detail: PullRequestDetailRecord) -> some View {
        let entry = detail.entry
        let info: (String, Color, String) = switch entry.mergeability {
        case .conflicting: ("exclamationmark.triangle.fill", palette.danger.color, ForgeText.conflictsWith.format(locale, entry.baseBranch))
        case .mergeable: ("checkmark.circle.fill", palette.statusOnline.color, ForgeText.noConflictsWith.format(locale, entry.baseBranch))
        case .behind: ("arrow.triangle.branch", palette.warning.color, detail.behindBy > 0 ? ForgeText.branchBehind.format(locale, "\(detail.behindBy)") : ForgeText.branch.string(locale))
        case .blocked, .unknown: ("arrow.triangle.branch", palette.iconMuted.color, ForgeText.branch.string(locale))
        }
        let isOpen = entry.state == .open || entry.state == .draft
        let canUpdate = viewModel.canWrite && isOpen && !detail.capabilities.allowedUpdateMethods.isEmpty && (entry.mergeability == .behind || detail.behindBy > 0)
        let canResolveConflicts = isOpen && entry.mergeability == .conflicting && canDrawAgentAction
        let conflictsPrompt = "Resolve merge conflicts on \(entry.changeRequestSingular) #\(viewModel.target.number) in \(viewModel.target.repository)."
        let menuTitle = canResolveConflicts && !canUpdate ? ForgeText.resolveAction.string(locale) : ForgeText.updateAction.string(locale)

        return HStack(spacing: 10) {
            Image(systemName: info.0).font(.system(size: 15, weight: .medium)).foregroundStyle(info.1)
            Text(info.2).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(2)
            Spacer(minLength: 4)
            if canUpdate || canResolveConflicts {
                Menu {
                    if canResolveConflicts { resolveConflictsMenuItem(prompt: conflictsPrompt) }
                    if canUpdate {
                        ForEach(detail.capabilities.allowedUpdateMethods, id: \.self) { method in
                            Button { Task { await viewModel.runAction(.updateBranch(method: method)) } } label: { Label(ForgeText.updateWith.format(locale, "\(method)"), systemImage: "arrow.triangle.2.circlepath") }
                                .disabled(viewModel.isPerformingAction)
                        }
                    }
                } label: {
                    Text(menuTitle).font(GoatTokens.Typography.pill).foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12).padding(.vertical, 6).background(palette.groupedCard.color).clipShape(Capsule())
                }
                .disabled(viewModel.isPerformingAction && !canResolveConflicts)
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    private func resolveConflictsMenuItem(prompt: String) -> some View {
        Button { PullRequestThreadNavigationHelper.launchDraftThread(prompt: prompt, target: viewModel.target, navigator: navigator) } label: {
            Label(ForgeText.resolveConflicts.string(locale), systemImage: "arrow.triangle.branch")
        }
    }

    private func mergeSplitRow(_ detail: PullRequestDetailRecord) -> some View {
        let entry = detail.entry
        let isDraft = entry.isDraft || entry.state == .draft
        let method = viewModel.preferredMergeMethod
        let stackEval = PullRequestStackMergeEvaluator.evaluate(
            stack: viewModel.stack,
            number: entry.number,
            singular: entry.changeRequestSingular,
            supportsStackActions: viewModel.supportsStackActions,
            isStackLoaded: viewModel.isStackLoaded,
            stackLoadError: viewModel.stackLoadError
        )
        let stackCount = stackEval.layers.count
        let blockedReason = detail.mergeBlockedReason ?? stackEval.blockedReason
        let canMerge = viewModel.canWrite && entry.state == .open && !isDraft && detail.autoMergeMethod == nil && entry.mergeability != .conflicting && blockedReason == nil && !viewModel.isPerformingAction
        let mergePresentation = PullRequestMergeButtonPresentation.resolve(
            mergeability: entry.mergeability, autoMergeMethod: detail.autoMergeMethod, method: method, stackCount: stackCount
        )
        let mergeAction: PullRequestMutationAction = if let stack = viewModel.stack, !stackEval.heads.isEmpty {
            .mergeStack(stackNumber: stack.number, method: method, expectedHeads: stackEval.heads)
        } else {
            .merge(method: method)
        }

        return VStack(alignment: .leading, spacing: 8) {
            if !viewModel.isConnected {
                GoatPrimaryButton(ForgeText.reconnectToMerge.string(locale), systemImage: "arrow.triangle.merge", isFullWidth: true, isDisabled: true) {}
            } else if entry.state == .merged {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.triangle.merge").font(.system(size: 14, weight: .semibold)).foregroundStyle(palette.prMerged.color)
                    Text(ForgeText.mergedInto.format(locale, entry.baseBranch)).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 4)
                    if viewModel.canWrite { GoatSecondaryButton(ForgeText.revert.string(locale), isDestructive: true) { viewModel.requestConfirmation(for: .revert) } }
                }
            } else if entry.state == .closed {
                GoatPrimaryButton(ForgeText.reopenTerm.format(locale, ForgeText.term(entry.changeRequestSingular, locale: locale)), systemImage: "arrow.uturn.left.circle", isFullWidth: true, isDisabled: !viewModel.canWrite || viewModel.isPerformingAction) {
                    viewModel.requestConfirmation(for: .reopen)
                }
            } else if isDraft {
                GoatPrimaryButton(ForgeText.markReady.string(locale), systemImage: "checkmark.circle", isFullWidth: true, isDisabled: !viewModel.canWrite || viewModel.isPerformingAction) {
                    Task { await viewModel.runAction(.ready) }
                }
            } else {
                HStack(spacing: 8) {
                    GoatPrimaryButton(mergePresentation.title, systemImage: mergePresentation.systemImage, isFullWidth: true, isDisabled: !canMerge) {
                        viewModel.requestConfirmation(for: mergeAction)
                    }
                    Menu {
                        ForEach(detail.capabilities.allowedMergeMethods) { option in
                            Button { viewModel.selectMergeMethod(option) } label: {
                                Label(option.title(locale), systemImage: option == method ? "checkmark" : "arrow.triangle.merge")
                            }
                        }
                        if detail.capabilities.autoMerge && viewModel.canWrite {
                            Divider()
                            if detail.autoMergeMethod != nil {
                                Button { viewModel.requestConfirmation(for: .disableAutoMerge) } label: { Label(ForgeText.disableAutoMerge.string(locale), systemImage: "xmark.circle") }
                            } else {
                                Button { viewModel.requestConfirmation(for: .enableAutoMerge(method: method)) } label: { Label(ForgeText.enableAutoMerge.string(locale), systemImage: "clock.arrow.circlepath") }
                                    .disabled(viewModel.stack != nil || !stackEval.canMergeSingle)
                            }
                        }
                    } label: {
                        Image(systemName: "chevron.down").font(.system(size: 14, weight: .semibold)).foregroundStyle(palette.icon.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color).clipShape(Circle())
                            .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    }
                    .accessibilityLabel(ForgeText.mergeOptions.string(locale))
                }
                if viewModel.isConnected, detail.autoMergeMethod == nil, let blockedReason, !blockedReason.isEmpty {
                    Text(blockedReason).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            if viewModel.stackLoadError != nil && viewModel.supportsStackActions {
                GoatSecondaryButton(ForgeText.retryStack.string(locale), systemImage: "arrow.clockwise", isFullWidth: true, isDisabled: viewModel.isReloadingStack) {
                    Task { await viewModel.reloadStack() }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    // MARK: - 3. Labels & 4. Description

    @ViewBuilder
    private func labelsSection(_ detail: PullRequestDetailRecord) -> some View {
        let labels = detail.entry.labels
        let canEditLabels = viewModel.isConnected && detail.capabilities.canWrite && detail.entry.canWrite && detail.capabilities.labels
        if !labels.isEmpty || canEditLabels {
            PullRequestFlowLayout(spacing: 6) {
                ForEach(labels) { label in PullRequestLabelPillView(label: label) }
                if canEditLabels {
                    Button { navigator?.navigate(.pullRequestLabels(viewModel.target)) } label: {
                        HStack(spacing: 4) {
                            Image(systemName: labels.isEmpty ? "tag" : "pencil").font(.system(size: 12, weight: .medium))
                            Text(labels.isEmpty ? ForgeText.addLabels.string(locale) : GoatL10n.string(.actionEdit, locale: locale)).font(GoatTokens.Typography.caption)
                        }
                        .foregroundStyle(palette.foregroundMuted.color).padding(.horizontal, 10).padding(.vertical, 4)
                        .background(palette.groupedCard.color).clipShape(Capsule())
                        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func descriptionSection(_ detail: PullRequestDetailRecord) -> some View {
        let trimmed = detail.body.trimmingCharacters(in: .whitespacesAndNewlines)
        let lines = detail.body.components(separatedBy: "\n")
        let isLong = lines.count > 8 || trimmed.count > 480

        return VStack(alignment: .leading, spacing: 10) {
            Text(ForgeText.descriptionTitle.string(locale)).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
            if trimmed.isEmpty {
                Text(ForgeText.noDescription.string(locale)).font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
            } else {
                let displayedBody = (isLong && !isDescriptionExpanded) ? lines.prefix(8).joined(separator: "\n") : detail.body
                let segments = PullRequestMarkdownDescriptionParser.parse(displayedBody)
                let canToggle = detail.capabilities.canEditChangeRequest && viewModel.canWrite
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(segments.enumerated()), id: \.offset) { _, segment in
                        switch segment {
                        case .markdown(let chunk):
                            ThreadMarkdownRendererView(
                                markdown: chunk,
                                isMutedProse: false,
                                insideBorderedSurface: true
                            )
                            .frame(maxWidth: .infinity, alignment: .leading)
                        case .taskItem(let lineIndex, let checked, let label):
                            Button {
                                guard canToggle else { return }
                                Task { await viewModel.toggleTaskItem(lineIndex: lineIndex) }
                            } label: {
                                HStack(alignment: .top, spacing: 8) {
                                    Image(systemName: checked ? "checkmark.square.fill" : "square")
                                        .font(.system(size: 14, weight: .medium))
                                        .foregroundStyle(checked ? palette.statusOnline.color : palette.iconMuted.color)
                                        .padding(.top, 2)
                                    Text(
                                        ThreadInlineMarkdownRenderer.attributedString(
                                            for: label,
                                            palette: palette,
                                            baseFont: GoatTokens.Typography.body,
                                            baseColor: palette.foreground.color
                                        )
                                    )
                                    .strikethrough(checked, color: palette.foregroundMuted.color)
                                    .multilineTextAlignment(.leading)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                            .buttonStyle(.plain)
                            .disabled(!canToggle)
                        }
                    }
                }
                if isLong {
                    Button(isDescriptionExpanded ? ForgeText.showLess.string(locale) : ForgeText.showMore.string(locale)) { isDescriptionExpanded.toggle() }
                        .font(GoatTokens.Typography.pill).foregroundStyle(palette.focus.color).buttonStyle(.plain)
                }
            }
            PullRequestReactionsBarView(reactions: detail.reactions, canReact: detail.capabilities.canReact && viewModel.isConnected) { kind, reacted in
                Task { await viewModel.toggleReaction(subjectID: nil, content: kind, reacted: reacted) }
            }
        }
        .padding(GoatTokens.Layout.cardPadding).frame(maxWidth: .infinity, alignment: .leading).goatCardStyle(palette)
    }

    // MARK: - 5. Changed Files

    private func changedFilesSection(_ detail: PullRequestDetailRecord) -> some View {
        let files = viewModel.visibleDiffFiles
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(ForgeText.changedFiles.string(locale)).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                    Text(changedFilesSummary(detail)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                }
                Spacer(minLength: 4)
                PullRequestDiffStatsView(additions: detail.entry.additions, deletions: detail.entry.deletions)
                Menu {
                    Button { viewModel.toggleHideTestFiles() } label: {
                        Label(ForgeText.hideTestFiles.string(locale), systemImage: viewModel.hideTestFiles ? "checkmark" : "line.3.horizontal.decrease")
                    }
                } label: {
                    Image(systemName: "line.3.horizontal.decrease.circle")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(viewModel.hideTestFiles ? palette.focus.color : palette.iconMuted.color).frame(width: 32, height: 32)
                }
                .accessibilityLabel(ForgeText.filterFiles.string(locale))
            }

            if !viewModel.changeBreakdown.isEmpty {
                Text(viewModel.changeBreakdown.map { "\($0.label) +\($0.additions) \u{2212}\($0.deletions)" }.joined(separator: " · "))
                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }

            if files.isEmpty {
                Text(viewModel.hideTestFiles && !viewModel.diffFiles.isEmpty ? ForgeText.allFilesHidden.string(locale) : ForgeText.noFilesLoaded.string(locale))
                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).padding(.vertical, 8)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(files.enumerated()), id: \.element.summary.id) { index, file in
                        if index > 0 { hairline }
                        changedFileRow(file, canToggleViewed: detail.capabilities.canToggleFilesViewed)
                            .id(PullRequestLinkState.fileID(file.summary.path))
                    }
                }
                .goatCardStyle(palette)
            }

            if viewModel.nextDiffCursor != nil {
                GoatSecondaryButton(viewModel.isLoadingMoreDiff ? ForgeText.loadingFiles.string(locale) : ForgeText.loadMoreFiles.string(locale), isFullWidth: true, isDisabled: viewModel.isLoadingMoreDiff) {
                    Task { await viewModel.loadMoreDiffFiles() }
                }
            }
        }
        .id(PullRequestLinkState.filesID)
    }

    private func changedFilesSummary(_ detail: PullRequestDetailRecord) -> String {
        let total = max(detail.entry.changedFiles, viewModel.diffFiles.count)
        var parts = [ForgeText.fileCount(total, locale: locale)]
        if !viewModel.viewedPaths.isEmpty { parts.append(ForgeText.viewedCount.format(locale, "\(viewModel.viewedPaths.count)")) }
        if viewModel.hiddenTestFilesCount > 0 { parts.append(ForgeText.testsHidden.format(locale, "\(viewModel.hiddenTestFilesCount)")) }
        return parts.joined(separator: " · ")
    }

    private func changedFileRow(_ file: DiffFileDetail, canToggleViewed: Bool) -> some View {
        let path = file.summary.path
        let isViewed = viewModel.viewedPaths.contains(path)
        let dir = PullRequestFilterRules.directoryName(for: path)
        let name = PullRequestFilterRules.fileBasename(for: path)

        return HStack(spacing: 10) {
            if canToggleViewed {
                Button { Task { await viewModel.toggleFileViewed(path: path) } } label: {
                    Image(systemName: isViewed ? "checkmark.circle.fill" : "circle")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(isViewed ? palette.statusOnline.color : palette.iconMuted.color).frame(width: 28, height: 28)
                }
                .buttonStyle(.plain).accessibilityLabel((isViewed ? ForgeText.markUnviewed : .markViewed).format(locale, name))
            }
            Button { navigator?.navigate(.pullRequestFile(.init(target: viewModel.target, path: path))) } label: {
                HStack(spacing: 8) {
                    Text(file.summary.status.shortCode).font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color)
                        .frame(width: 20, height: 20).background(palette.groupedCard.color).clipShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
                    VStack(alignment: .leading, spacing: 1) {
                        Text(name).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                        if !dir.isEmpty { Text(dir).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1) }
                    }
                    Spacer(minLength: 4)
                    PullRequestDiffStatsView(additions: file.summary.additions, deletions: file.summary.deletions)
                    Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.vertical, 10)
    }

    private func launchAgentAction(prompt: String) {
        PullRequestThreadNavigationHelper.launchDraftThread(prompt: prompt, target: viewModel.target, navigator: navigator)
    }

    private var hairline: some View { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
}
