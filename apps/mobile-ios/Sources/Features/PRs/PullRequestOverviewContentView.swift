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
    }

    private var canDrawDraftThread: Bool { PullRequestThreadNavigationHelper.canDrawDraft(navigator: navigator) }

    /// Prompted overview agent actions ("Fix failing checks", "Resolve conflicts") require a destination that
    /// carries the task prompt (draft thread today, or existing-thread composer draft injection once #6567 lands).
    private var canDrawAgentAction: Bool { viewModel.isConnected && canDrawDraftThread }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if let detail = viewModel.detail {
                if showsIdentity { PullRequestIdentityHeaderView(viewModel: viewModel) }
                if let stack = viewModel.stack, !stack.layers.isEmpty { stackCard(stack, entry: detail.entry) }
                statusAndMergeGroup(detail); PullRequestCandidateMetadataCard(viewModel: viewModel, detail: detail); labelsSection(detail); descriptionSection(detail); changedFilesSection(detail)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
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
                    Text("Stack").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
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
                            Text("Current").font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color).padding(.horizontal, 8).padding(.vertical, 3).background(palette.groupedCard.color).clipShape(Capsule())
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
                Text("Base: \(stack.baseBranch). Open a layer to review it or merge the stack through that layer.")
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
                onViewCheckLog: checkLogHandler
            )
            hairline; reviewersRow(detail); hairline; branchRow(detail); hairline; mergeSplitRow(detail)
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
        let summary = changes > 0 ? "\(changes) requested changes" : (approved > 0 ? "\(approved) approved" : (pending > 0 ? "\(pending) requested" : "No reviewers"))

        return VStack(alignment: .leading, spacing: 0) {
            Button { isReviewersExpanded.toggle() } label: {
                HStack(spacing: 10) {
                    Image(systemName: "person.2").font(.system(size: 15, weight: .medium)).foregroundStyle(palette.icon.color)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Reviewers").font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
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
                                Text("Outdated").font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color)
                                    .padding(.horizontal, 6).padding(.vertical, 2).background(palette.groupedCard.color).clipShape(Capsule())
                            }
                            reviewerVerdictPill(reviewer)
                        }
                    }
                    if canRequest {
                        GoatSecondaryButton("Request review", systemImage: "person.badge.plus", isFullWidth: true) { navigator?.navigate(.pullRequestReviewers(viewModel.target)) }.padding(.top, 4)
                    } else if let url = URL(string: detail.entry.url) {
                        GoatSecondaryButton("View reviewers on \(detail.entry.providerName)", systemImage: "arrow.up.right", isFullWidth: true) { openURL(url) }.padding(.top, 4)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.bottom, GoatTokens.Layout.cardPadding)
            }
        }
    }

    private func reviewerVerdictPill(_ reviewer: PullRequestReviewerEntry) -> some View {
        let visual: (String, Color) = switch reviewer.reviewState?.uppercased() {
        case "APPROVED": ("Approved", palette.statusOnline.color)
        case "CHANGES_REQUESTED": ("Changes requested", palette.danger.color)
        case "COMMENTED": ("Commented", palette.foregroundMuted.color)
        default: (reviewer.isRequested ? "Requested" : "Pending", palette.foregroundMuted.color)
        }
        return Text(visual.0).font(GoatTokens.Typography.badge).foregroundStyle(visual.1)
    }

    private func branchRow(_ detail: PullRequestDetailRecord) -> some View {
        let entry = detail.entry
        let info: (String, Color, String) = switch entry.mergeability {
        case .conflicting: ("exclamationmark.triangle.fill", palette.danger.color, "Conflicts with \(entry.baseBranch)")
        case .mergeable: ("checkmark.circle.fill", palette.statusOnline.color, "No conflicts with \(entry.baseBranch)")
        case .behind: ("arrow.triangle.branch", palette.warning.color, detail.behindBy > 0 ? "Branch (\(detail.behindBy) behind)" : "Branch")
        case .blocked, .unknown: ("arrow.triangle.branch", palette.iconMuted.color, "Branch")
        }
        let isOpen = entry.state == .open || entry.state == .draft
        let canUpdate = viewModel.canWrite && isOpen && !detail.capabilities.allowedUpdateMethods.isEmpty && (entry.mergeability == .behind || detail.behindBy > 0)
        let canResolveConflicts = isOpen && entry.mergeability == .conflicting && canDrawAgentAction
        let conflictsPrompt = "Resolve merge conflicts on \(entry.changeRequestSingular) #\(viewModel.target.number) in \(viewModel.target.repository)."
        let menuTitle = canResolveConflicts && !canUpdate ? "Resolve" : "Update"

        return HStack(spacing: 10) {
            Image(systemName: info.0).font(.system(size: 15, weight: .medium)).foregroundStyle(info.1)
            Text(info.2).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(2)
            Spacer(minLength: 4)
            if canUpdate || canResolveConflicts {
                Menu {
                    if canResolveConflicts { resolveConflictsMenuItem(prompt: conflictsPrompt) }
                    if canUpdate {
                        ForEach(detail.capabilities.allowedUpdateMethods, id: \.self) { method in
                            Button { Task { await viewModel.runAction(.updateBranch(method: method)) } } label: { Label("Update with \(method)", systemImage: "arrow.triangle.2.circlepath") }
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
            Label("Resolve conflicts", systemImage: "arrow.triangle.branch")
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
                GoatPrimaryButton("Reconnect to merge", systemImage: "arrow.triangle.merge", isFullWidth: true, isDisabled: true) {}
            } else if entry.state == .merged {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.triangle.merge").font(.system(size: 14, weight: .semibold)).foregroundStyle(palette.prMerged.color)
                    Text("Merged into \(entry.baseBranch)").font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 4)
                    if viewModel.canWrite { GoatSecondaryButton("Revert", isDestructive: true) { viewModel.requestConfirmation(for: .revert) } }
                }
            } else if entry.state == .closed {
                GoatPrimaryButton("Reopen \(entry.changeRequestSingular)", systemImage: "arrow.uturn.left.circle", isFullWidth: true, isDisabled: !viewModel.canWrite || viewModel.isPerformingAction) {
                    viewModel.requestConfirmation(for: .reopen)
                }
            } else if isDraft {
                GoatPrimaryButton("Mark ready for review", systemImage: "checkmark.circle", isFullWidth: true, isDisabled: !viewModel.canWrite || viewModel.isPerformingAction) {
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
                                Label(option.rawValue, systemImage: option == method ? "checkmark" : "arrow.triangle.merge")
                            }
                        }
                        if detail.capabilities.autoMerge && viewModel.canWrite {
                            Divider()
                            if detail.autoMergeMethod != nil {
                                Button { viewModel.requestConfirmation(for: .disableAutoMerge) } label: { Label("Disable auto-merge", systemImage: "xmark.circle") }
                            } else {
                                Button { viewModel.requestConfirmation(for: .enableAutoMerge(method: method)) } label: { Label("Enable auto-merge", systemImage: "clock.arrow.circlepath") }
                                    .disabled(viewModel.stack != nil || !stackEval.canMergeSingle)
                            }
                        }
                    } label: {
                        Image(systemName: "chevron.down").font(.system(size: 14, weight: .semibold)).foregroundStyle(palette.icon.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color).clipShape(Circle())
                            .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    }
                    .accessibilityLabel("Merge options")
                }
                if viewModel.isConnected, detail.autoMergeMethod == nil, let blockedReason, !blockedReason.isEmpty {
                    Text(blockedReason).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            if viewModel.stackLoadError != nil && viewModel.supportsStackActions {
                GoatSecondaryButton("Retry stack lookup", systemImage: "arrow.clockwise", isFullWidth: true, isDisabled: viewModel.isReloadingStack) {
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
                            Text(labels.isEmpty ? "Add labels" : "Edit").font(GoatTokens.Typography.caption)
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
            Text("Description").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
            if trimmed.isEmpty {
                Text("No description provided.").font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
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
                    Button(isDescriptionExpanded ? "Show less" : "Show more") { isDescriptionExpanded.toggle() }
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
                    Text("Changed files").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                    Text(changedFilesSummary(detail)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                }
                Spacer(minLength: 4)
                PullRequestDiffStatsView(additions: detail.entry.additions, deletions: detail.entry.deletions)
                Menu {
                    Button { viewModel.toggleHideTestFiles() } label: {
                        Label("Hide test files", systemImage: viewModel.hideTestFiles ? "checkmark" : "line.3.horizontal.decrease")
                    }
                } label: {
                    Image(systemName: "line.3.horizontal.decrease.circle")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(viewModel.hideTestFiles ? palette.focus.color : palette.iconMuted.color).frame(width: 32, height: 32)
                }
                .accessibilityLabel("Filter changed files")
            }

            if !viewModel.changeBreakdown.isEmpty {
                Text(viewModel.changeBreakdown.map { "\($0.label) +\($0.additions) \u{2212}\($0.deletions)" }.joined(separator: " · "))
                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
            }

            if files.isEmpty {
                Text(viewModel.hideTestFiles && !viewModel.diffFiles.isEmpty ? "All loaded files are hidden by the test filter." : "No changed files loaded.")
                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).padding(.vertical, 8)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(files.enumerated()), id: \.element.summary.id) { index, file in
                        if index > 0 { hairline }
                        changedFileRow(file, canToggleViewed: detail.capabilities.canToggleFilesViewed)
                    }
                }
                .goatCardStyle(palette)
            }

            if viewModel.nextDiffCursor != nil {
                GoatSecondaryButton(viewModel.isLoadingMoreDiff ? "Loading files…" : "Load more files", isFullWidth: true, isDisabled: viewModel.isLoadingMoreDiff) {
                    Task { await viewModel.loadMoreDiffFiles() }
                }
            }
        }
        .id("pr-overview-files")
    }

    private func changedFilesSummary(_ detail: PullRequestDetailRecord) -> String {
        let total = max(detail.entry.changedFiles, viewModel.diffFiles.count)
        var parts = [total == 1 ? "1 file" : "\(total) files"]
        if !viewModel.viewedPaths.isEmpty { parts.append("\(viewModel.viewedPaths.count) viewed") }
        if viewModel.hiddenTestFilesCount > 0 { parts.append("\(viewModel.hiddenTestFilesCount) tests hidden") }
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
                .buttonStyle(.plain).accessibilityLabel(isViewed ? "Mark \(name) unviewed" : "Mark \(name) viewed")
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

public struct PullRequestChecksRow: View {
    @Environment(\.goatPalette) private var palette
    public let checks: [PrCheckRunItem]
    public let rollupState: PrCheckRollupState
    public let checksUrl: String?
    public let providerName: String
    public let canApproveWorkflows: Bool
    @Binding public var isExpanded: Bool
    public let onApproveWorkflows: () -> Void
    public let onOpenChecks: (URL) -> Void
    public let onFixFailingChecks: (() -> Void)?
    public let onViewCheckLog: ((PrCheckRunItem) -> Void)?

    public init(
        checks: [PrCheckRunItem], rollupState: PrCheckRollupState, checksUrl: String?, providerName: String,
        canApproveWorkflows: Bool, isExpanded: Binding<Bool>, onApproveWorkflows: @escaping () -> Void,
        onOpenChecks: @escaping (URL) -> Void, onFixFailingChecks: (() -> Void)? = nil,
        onViewCheckLog: ((PrCheckRunItem) -> Void)? = nil
    ) {
        self.checks = checks; self.rollupState = rollupState; self.checksUrl = checksUrl; self.providerName = providerName
        self.canApproveWorkflows = canApproveWorkflows; self._isExpanded = isExpanded
        self.onApproveWorkflows = onApproveWorkflows; self.onOpenChecks = onOpenChecks
        self.onFixFailingChecks = onFixFailingChecks; self.onViewCheckLog = onViewCheckLog
    }

    public static func sortPriority(for item: PrCheckRunItem) -> Int {
        if item.status != .completed && item.conclusion == .pending { return 2 }
        return switch item.conclusion {
        case .failure, .timedOut: 0
        case .actionRequired: 1
        case .pending: 2
        case .cancelled: 3
        case .neutral: 4
        case .skipped: 5
        case .success: 6
        }
    }

    private var sortedChecks: [PrCheckRunItem] {
        checks.sorted {
            let lp = Self.sortPriority(for: $0), rp = Self.sortPriority(for: $1)
            return lp == rp ? $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending : lp < rp
        }
    }

    public var body: some View {
        let rollup = rollupVisual
        return VStack(alignment: .leading, spacing: 0) {
            Button { isExpanded.toggle() } label: {
                HStack(spacing: 10) {
                    Image(systemName: rollup.symbol).font(.system(size: 15, weight: .semibold)).foregroundStyle(rollup.tint)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(rollupState.label).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                        if !checks.isEmpty { Text("\(checks.count) check\(checks.count == 1 ? "" : "s")").font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits() }
                    }
                    Spacer(minLength: 4)
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                }
                .padding(GoatTokens.Layout.cardPadding).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    if let onFixFailingChecks {
                        GoatSecondaryButton("Fix failing checks", systemImage: "wrench", isFullWidth: true, action: onFixFailingChecks)
                    }
                    ForEach(sortedChecks) { check in
                        let visual = checkVisual(for: check)
                        Button {
                            if let onViewCheckLog, check.detailsURL != nil {
                                onViewCheckLog(check)
                            } else if let raw = check.detailsURL, let url = URL(string: raw) {
                                onOpenChecks(url)
                            }
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: visual.symbol).font(.system(size: 13, weight: .semibold)).foregroundStyle(visual.tint)
                                Text(check.name).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                                Spacer(minLength: 4)
                                if check.detailsURL != nil {
                                    Image(systemName: onViewCheckLog != nil ? "doc.text" : "arrow.up.right")
                                        .font(.system(size: 12, weight: .medium))
                                        .foregroundStyle(palette.iconMuted.color)
                                }
                            }
                            .padding(.vertical, 2).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).disabled(check.detailsURL == nil)
                    }
                    if canApproveWorkflows { GoatPrimaryButton("Approve workflows", systemImage: "checkmark.shield", isFullWidth: true, action: onApproveWorkflows) }
                    if let checksUrl, let url = URL(string: checksUrl) { GoatSecondaryButton("Open checks on \(providerName)", systemImage: "arrow.up.right", isFullWidth: true) { onOpenChecks(url) } }
                }
                .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.bottom, GoatTokens.Layout.cardPadding)
            }
        }
    }

    private var rollupVisual: (symbol: String, tint: Color) {
        switch rollupState {
        case .passing: ("checkmark.circle.fill", palette.statusOnline.color)
        case .failing: ("xmark.circle.fill", palette.danger.color)
        case .pending: ("clock.fill", palette.warning.color)
        case .cancelled: ("slash.circle", palette.iconMuted.color)
        case .empty: ("minus.circle", palette.iconMuted.color)
        }
    }

    private func checkVisual(for item: PrCheckRunItem) -> (symbol: String, tint: Color) {
        switch item.conclusion {
        case .success: ("checkmark.circle.fill", palette.statusOnline.color)
        case .failure, .timedOut: ("xmark.circle.fill", palette.danger.color)
        case .actionRequired: ("exclamationmark.circle.fill", palette.warning.color)
        case .pending: ("clock.fill", palette.warning.color)
        case .cancelled, .neutral, .skipped: ("minus.circle", palette.iconMuted.color)
        }
    }
}

private struct PullRequestCheckLogSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss

    let target: GoatPullRequestTarget
    let check: PrCheckRunItem
    let providerName: String
    let loader: any PullRequestCheckLogLoading
    let onOpenExternal: (URL) -> Void

    @State private var isLoading = false
    @State private var result: PullRequestCheckLogResult?
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            Group {
                if isLoading && result == nil {
                    GoatLoadingSkeletonView(label: "Loading check log…", rowCount: 4)
                } else if let errorMessage, result == nil {
                    GoatErrorStateView(
                        title: "Couldn't load check log",
                        message: errorMessage,
                        onRetry: { Task { await load() } }
                    )
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                            if let detail = result?.detail, !detail.isEmpty {
                                Text(detail)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            if let log = result?.log, !log.isEmpty {
                                Text(log)
                                    .font(GoatTokens.Typography.mono)
                                    .foregroundStyle(palette.foreground.color)
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(GoatTokens.Layout.cardPadding)
                                    .background(palette.groupedCard.color)
                                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                            } else {
                                Text("No log output returned for this check run.")
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            if let raw = check.detailsURL, let url = URL(string: raw) {
                                GoatSecondaryButton("Open on \(providerName)", systemImage: "arrow.up.right", isFullWidth: true) {
                                    onOpenExternal(url)
                                }
                            }
                        }
                        .padding(GoatTokens.Layout.screenHorizontalPadding)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(check.name)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDetents([.fraction(0.75), .large])
        .presentationDragIndicator(.visible)
        #endif
        .task(id: check.id) { await load() }
    }

    private func load() async {
        guard let url = check.detailsURL, !url.isEmpty else {
            errorMessage = "This check run does not provide a log URL."
            return
        }
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            result = try await loader.loadPullRequestCheckLog(target: target, checkURL: url)
        } catch {
            let raw = ((error as? any LocalizedError)?.errorDescription ?? error.localizedDescription)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            errorMessage = raw.isEmpty ? "Couldn't load the check log." : raw
        }
    }
}

private struct PullRequestFlowLayout: Layout {
    var spacing: CGFloat = 6
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity; var x: CGFloat = 0, y: CGFloat = 0, h: CGFloat = 0
        for s in subviews { let sz = s.sizeThatFits(.unspecified); if x + sz.width > maxW, x > 0 { x = 0; y += h + spacing; h = 0 }; x += sz.width + spacing; h = max(h, sz.height) }
        return CGSize(width: maxW.isFinite ? maxW : x, height: y + h)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, h: CGFloat = 0
        for s in subviews { let sz = s.sizeThatFits(.unspecified); if x + sz.width > bounds.maxX, x > bounds.minX { x = bounds.minX; y += h + spacing; h = 0 }; s.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(sz)); x += sz.width + spacing; h = max(h, sz.height) }
    }
}
