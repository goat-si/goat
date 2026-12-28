import SwiftUI

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Tap and long-press with a pressed tint, as RN `WorkLogPressable` (`features/threads/work-log-layout.tsx:39-69`).
struct ThreadWorkLogPressable: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let onTap: (() -> Void)?
    let onLongPress: () -> Void
    @State private var isPressed = false

    func body(content: Content) -> some View {
        content
            .padding(.horizontal, 2)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(isPressed ? palette.rowSelected.color : Color.clear)
            )
            .contentShape(Rectangle())
            .onTapGesture { onTap?() }
            .onLongPressGesture(minimumDuration: 0.45) {
                onLongPress()
            } onPressingChanged: { pressing in
                isPressed = pressing
            }
    }
}

enum ThreadFeedClipboard {
    static func copy(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

/// "+6 −2" in diff ink (RN `PullRequestDiffStats` compact).
struct ThreadLineCountsView: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Environment(\.goatPalette) private var palette
    let counts: ThreadFeedLineCounts

    var body: some View {
        HStack(spacing: 4) {
            Text("+\(counts.additions)").foregroundStyle(palette.diffAddForeground.color)
            Text("\u{2212}\(counts.deletions)").foregroundStyle(palette.diffRemoveForeground.color)
        }
        .font(.caption.weight(.medium))
        .monospacedDigit()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(GoatL10n.sourceText("\(counts.additions) lines added, \(counts.deletions) removed", locale: locale))
    }
}

/// One work item (RN `ThreadWorkLogRow`, `features/threads/thread-work-log.tsx:995-1570`).
public struct ThreadWorkActivityRowView: View {
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadMcpAppContext) private var mcpContext
    @Environment(\.threadWorkspaceRoot) private var workspaceRoot
    @Environment(\.openURL) private var openURL
    @Environment(\.sentAttachmentLoader) private var sentAttachmentLoader
    @Environment(\.goatActiveThreadRef) private var activeThreadRef
    public let row: ThreadWorkActivityRow
    public let isExpanded: Bool
    public let isCopied: Bool
    public let onToggle: () -> Void
    public let onCopied: () -> Void
    /// Opens a child agent's thread; nil when no thread screen can open, and the row is then a plain work row.
    public let onOpenThread: ((String) -> Void)?
    /// Lazily loaded inline diff state for `.fileChange` rows when `activity.inlineDiff == nil`.
    public let inlineDiffState: ThreadInlineFileDiffState?
    /// Triggers lazy `get_turn_item` / checkpoint diff fetch (`Bool` = `forceRetry`).
    public let onLoadInlineDiff: ((Bool) -> Void)?
    /// Opens the full review diff screen for the enclosing turn checkpoint.
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    /// Remote-aware lazy `get_turn_item` loader (`itemID`, `runID`) returning raw JSON or text.
    public let turnItemDetailLoader: (@Sendable (_ itemID: String, _ runID: String?) async throws -> String)?
    /// Optional thread scope for cache isolation and target-machine child thread routing.
    public let currentThreadID: String?
    public let currentEnvironmentID: String?
    public let currentMachineNodeID: String?
    public let currentMachineName: String?

    @State private var localFetchState: ThreadWorkItemDetailFetchState?
    @State private var localFetchKey: String?
    @State private var localToolImages: [ThreadToolImage] = []

    public init(
        row: ThreadWorkActivityRow, isExpanded: Bool, isCopied: Bool,
        onToggle: @escaping () -> Void, onCopied: @escaping () -> Void,
        onOpenThread: ((String) -> Void)?,
        inlineDiffState: ThreadInlineFileDiffState? = nil,
        onLoadInlineDiff: ((Bool) -> Void)? = nil,
        onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)? = nil,
        turnItemDetailLoader: (@Sendable (_ itemID: String, _ runID: String?) async throws -> String)? = nil,
        currentThreadID: String? = nil, currentEnvironmentID: String? = nil,
        currentMachineNodeID: String? = nil, currentMachineName: String? = nil
    ) {
        self.row = row; self.isExpanded = isExpanded; self.isCopied = isCopied
        self.onToggle = onToggle; self.onCopied = onCopied; self.onOpenThread = onOpenThread
        self.inlineDiffState = inlineDiffState; self.onLoadInlineDiff = onLoadInlineDiff
        self.onOpenTurnDiff = onOpenTurnDiff; self.turnItemDetailLoader = turnItemDetailLoader
        self.currentThreadID = currentThreadID; self.currentEnvironmentID = currentEnvironmentID
        self.currentMachineNodeID = currentMachineNodeID; self.currentMachineName = currentMachineName
    }

    private var activity: ThreadFeedActivity { row.activity }
    private var canExpandRow: Bool { row.canExpand }
    private var hasInlineWireDiff: Bool {
        guard let diff = activity.inlineDiff else { return false }
        return !diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var usesInlineDiffSurface: Bool {
        activity.kind == .fileChange && activity.lifecycle != .failed
            && (hasInlineWireDiff || activity.patchOmitted || row.turnCheckpoint != nil)
    }
    private var effectiveInlineDiffState: ThreadInlineFileDiffState? {
        inlineDiffState ?? mcpContext?.viewModel.feedState.inlineFileDiffState(for: activity.id)
    }
    var openFullDiffAction: (() -> Void)? {
        guard let onOpenTurnDiff else { return nil }
        let checkpoint = row.turnCheckpoint ?? ThreadFeedCheckpoint(
            runID: activity.runID ?? "",
            fileCount: max(1, activity.changedFiles.count),
            additions: activity.lineCounts?.additions ?? 0,
            deletions: activity.lineCounts?.deletions ?? 0,
            turnCount: nil
        )
        return { onOpenTurnDiff(checkpoint) }
    }
    private var inlineDiffLoadKey: String {
        let cpKey = row.turnCheckpoint.map { cp in
            cp.turnCount.map { "turn:\($0)" } ?? "cp"
        } ?? "none"
        return "\(activity.id)::\(cpKey)"
    }
    private var inlineDisplayPath: String? {
        ThreadInlineFileDiffExtractor.displayPath(
            for: activity.changedFiles,
            fallbackLabel: activity.displayLabel,
            workspaceRoot: workspaceRoot
        )
    }
    private var detailCacheKey: String {
        ThreadWorkItemDetailCache.cacheKey(
            threadID: currentThreadID ?? mcpContext?.viewModel.inlineDiffScopedThreadID,
            itemID: activity.id,
            runID: activity.runID,
            lifecycle: activity.lifecycle
        )
    }
    private var fetchedDetailState: ThreadWorkItemDetailFetchState? {
        if localFetchKey == detailCacheKey, let localFetchState { return localFetchState }
        return ThreadWorkItemDetailCache.defaultForCurrentProcess?.state(forKey: detailCacheKey)
    }
    private var fetchedDetail: ThreadWorkItemFetchedDetail? {
        if case .loaded(let detail) = fetchedDetailState { return detail }
        return nil
    }
    private var effectiveScreenCell: ThreadScreenCellData? {
        fetchedDetail?.screenCell ?? activity.screenCell
    }
    private var needsLazyTurnItemFetch: Bool {
        guard activity.kind != .fileChange else { return false }
        return activity.needsLazyDetailFetch
    }
    private var effectiveTurnItemDetailLoader: (@Sendable (_ itemID: String, _ runID: String?) async throws -> String)? {
        if let turnItemDetailLoader { return turnItemDetailLoader }
        guard let vm = mcpContext?.viewModel else { return nil }
        let client = vm.client
        let scopedThreadID = vm.inlineDiffScopedThreadID
        return { itemID, runID in
            if let detailClient = client as? any GoatCoreTurnItemDetailClient {
                return try await detailClient.loadTurnItemRawJSON(threadID: scopedThreadID, itemID: itemID, runID: runID)
            }
            return try await client.loadKeptItemOutput(threadID: scopedThreadID, itemID: itemID)
        }
    }
    private var effectiveAttachmentLoader: (any SentAttachmentLoading)? {
        sentAttachmentLoader ?? (mcpContext?.viewModel.client as? any SentAttachmentLoading)
    }
    private var effectiveAttachmentThreadRef: GoatThreadRef? {
        activeThreadRef ?? mcpContext?.viewModel.inlineDiffReviewThreadRef
    }
    /// The child thread this row opens (machine-qualified when `targetMachineNodeID` / `targetMachineName` names another machine).
    private var openableChild: String? {
        guard onOpenThread != nil, let rawChild = activity.notifiedChildThreadID else { return nil }
        if activity.kind == .threadCreated, let scoped = activity.turnThreadCards.first?.resolvedOpenThreadID {
            return scoped
        }
        return TurnThreadCardsProjector.openThreadIdentifier(
            threadID: rawChild,
            targetMachineNodeID: activity.targetMachineNodeID,
            targetMachineName: activity.targetMachineName,
            currentThreadID: currentThreadID ?? mcpContext?.viewModel.threadID,
            currentEnvironmentID: currentEnvironmentID ?? mcpContext?.environmentID,
            currentMachineNodeID: currentMachineNodeID,
            currentMachineName: currentMachineName ?? mcpContext?.viewModel.feedDetail?.summary.machineName
        )
    }
    private var iconColor: Color { ThreadRNFeedStyle.footerIconSubtle(for: palette).color }

    public var body: some View {
        if activity.isSevereProviderError {
            errorRow
        } else if activity.kind == .runInterruptResult {
            ThreadRunEndRowView(activity: activity, onCopy: copy)
        } else if ThreadRunningToolRowView.handles(activity) {
            ThreadRunningToolRowView(row: row, isExpanded: isExpanded, isCopied: isCopied, onToggle: onToggle, onCopied: onCopied)
        } else {
            VStack(alignment: .leading, spacing: 0) {
                header
                if isExpanded, canExpandRow {
                    details
                        .transition(.opacity)
                }
            }
        }
    }

    private var label: String {
        if isExpanded, activity.kind == .reasoning {
            return ThreadWorkLogL10n.thought(inProgress: activity.lifecycle == .inProgress)
        }
        if let sc = effectiveScreenCell {
            return sc.inlinePrimary
        }
        return row.standInLabel ?? activity.displayLabel
    }

    private var header: some View {
        HStack(spacing: ThreadWorkLogMetrics.iconGap) {
            if row.isLive && !isExpanded {
                ThreadShimmerLabel(label, glyph: activity.rowGlyph)
            } else {
                WorkLogSurfaceIconView(iconHash: activity.screenCell?.iconHash, glyph: activity.surfaceGlyph, color: glyphColor)
                labelText
            }
            HStack(spacing: 4) {
                if isCopied {
                    Text(GoatL10n.sourceText("Copied"))
                        .goatFont(.badge, emphasized: true)
                        .foregroundStyle(palette.statusOnline.color)
                        .padding(.trailing, 4)
                }
                if let meta = effectiveScreenCell?.inlineMeta, !isCopied {
                    Text(meta)
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(tertiaryInk)
                        .lineLimit(1)
                        .padding(.trailing, 4)
                }
                if let calls = activity.extras?.codeCalls, !isCopied {
                    Text(calls.summary(GoatL10n.activeLocale))
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(tertiaryInk)
                        .lineLimit(1)
                        .padding(.trailing, 4)
                }
                if let autoReview = activity.autoReview, !isCopied {
                    ThreadAutoReviewBadgeView(decision: autoReview).padding(.trailing, 4)
                }
                if let counts = activity.lineCounts {
                    ThreadLineCountsView(counts: counts).padding(.trailing, 4)
                }
                if !isExpanded, let sc = effectiveScreenCell, !sc.images.isEmpty {
                    Image(systemName: "photo")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(iconColor)
                        .frame(width: 16, height: 16)
                        .accessibilityHidden(true)
                }
                Group {
                    if canExpandRow {
                        ThreadDisclosureChevronView(isExpanded: isExpanded, direction: .down, size: 11, color: iconColor)
                    } else if openableChild != nil {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(iconColor)
                    } else {
                        Color.clear
                    }
                }
                .frame(width: 16, height: 16)
            }
            .fixedSize()
        }
        .frame(minHeight: ThreadWorkLogMetrics.rowMinHeight)
        .modifier(ThreadWorkLogPressable(onTap: tap, onLongPress: copy))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityHint(accessibilityHint)
        .accessibilityAddTraits(canExpandRow || openableChild != nil ? .isButton : [])
        .accessibilityAction(named: GoatL10n.sourceText("Copy")) { copy() }
    }

    private var labelText: some View {
        var text = Text(label)
        if let answer = activity.questionAnswer {
            text = text + Text("  \(answer)").foregroundStyle(isExpanded ? tertiaryInk : palette.foreground.color)
        }
        return text
            .font(ThreadWorkLogMetrics.labelFont)
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(1)
            .truncationMode(.tail)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var tertiaryInk: Color { ThreadRNFeedStyle.footerSecondaryInk(for: palette).color }

    /// A failed call draws its glyph at 40% danger (`thread-work-log.tsx:1340-1348`).
    private var glyphColor: Color {
        if activity.isUsageLimit { return palette.warning.color }
        if activity.kind == .systemNotice { return palette.danger.color }
        if activity.outcome == .failure { return palette.danger.color.opacity(0.4) }
        return iconColor
    }

    private var accessibilityLabel: String {
        var value = label
        if let answer = activity.questionAnswer { value += ": \(answer)" }
        if let counts = activity.lineCounts {
            value += ", " + ThreadWorkLogCopy.lineCounts(added: counts.additions, removed: counts.deletions, GoatL10n.activeLocale)
        }
        if activity.outcome == .failure { value += ", " + ThreadWorkLogCopy.toolCallFailed(GoatL10n.activeLocale) }
        if let calls = activity.extras?.codeCalls { value += ", " + calls.summary(GoatL10n.activeLocale) }
        if let autoReview = activity.autoReview { value += ", " + autoReview.localizedLabel(locale: GoatL10n.activeLocale) }
        return value
    }

    private var accessibilityHint: String {
        if openableChild != nil {
            if activity.kind == .threadCreated || activity.turnThreadCards.first?.childKind == .subthread {
                return GoatL10n.sourceText("Opens this thread. Long press to copy.")
            }
            return GoatL10n.sourceText("Opens this agent's thread. Long press to copy.")
        }
        if canExpandRow {
            return isExpanded
                ? GoatL10n.sourceText("Double tap to hide full details. Long press to copy.")
                : GoatL10n.sourceText("Double tap to show full details. Long press to copy.")
        }
        return GoatL10n.sourceText("Long press to copy.")
    }

    private func tap() {
        if let child = openableChild, let onOpenThread {
            onOpenThread(child)
            return
        }
        guard canExpandRow else { return }
        haptics?.selectionTick()
        if !isExpanded, usesInlineDiffSurface, !hasInlineWireDiff {
            triggerInlineDiffLoad(forceRetry: false)
        }
        onToggle()
    }

    private func triggerTurnItemDetailLoad(forceRetry: Bool) {
        guard let loader = effectiveTurnItemDetailLoader else { return }
        let key = detailCacheKey
        let captured = activity
        Task { @MainActor in
            await performTurnItemDetailLoad(key: key, activity: captured, forceRetry: forceRetry, loader: loader)
        }
    }

    @MainActor
    private func performTurnItemDetailLoad(
        key: String, activity: ThreadFeedActivity, forceRetry: Bool,
        loader: @escaping @Sendable (_ itemID: String, _ runID: String?) async throws -> String
    ) async {
        localFetchKey = key
        localFetchState = .loading
        let next: ThreadWorkItemDetailFetchState
        let images: [ThreadToolImage]
        if let cache = ThreadWorkItemDetailCache.defaultForCurrentProcess {
            next = await cache.load(key: key, activity: activity, forceRetry: forceRetry, fetcher: loader)
            images = cache.toolImages(forKey: key)
        } else {
            let ephemeral = ThreadWorkItemDetailCache(maxEntries: 4)
            next = await ephemeral.load(key: key, activity: activity, forceRetry: forceRetry, fetcher: loader)
            images = ephemeral.toolImages(forKey: key)
        }
        if localFetchKey == key {
            localFetchState = next
            localToolImages = images
        }
    }

    private func triggerInlineDiffLoad(forceRetry: Bool) {
        if let onLoadInlineDiff {
            onLoadInlineDiff(forceRetry)
            return
        }
        if let vm = mcpContext?.viewModel {
            let capturedRow = row
            Task { @MainActor in
                await vm.ensureInlineFileDiffLoaded(for: capturedRow, forceRetry: forceRetry)
            }
        }
    }

    private func copy() {
        var parts: [String] = []
        let kept = ThreadToolImageParser.output(detailText: activity.detail)
        let candidates: [String?] = [
            activity.label,
            fetchedDetail?.callText ?? activity.callText,
            fetchedDetail?.outputText ?? (kept == nil ? activity.detail : kept?.text),
        ]
        for part in candidates {
            guard let part, !part.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            if !parts.contains(part) { parts.append(part) }
        }
        ThreadFeedClipboard.copy(parts.isEmpty ? activity.copyText : parts.joined(separator: "\n"))
        haptics?.selectionTick()
        onCopied()
    }

    @ViewBuilder
    private var details: some View {
        let isReasoning = activity.kind == .reasoning
        VStack(alignment: .leading, spacing: 6) {
            if let answer = activity.questionAnswer {
                Text(answer)
                    .font(ThreadWorkLogMetrics.labelFont)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            if usesInlineDiffSurface {
                inlineDiffContent
            } else if let sc = effectiveScreenCell {
                screenCellDetails(sc)
            } else if let taskList = activity.taskList {
                ThreadPlanChecklistView(taskList: taskList)
            } else {
                standardExpandedDetails(isReasoning: isReasoning)
            }
        }
        .padding(.leading, isReasoning ? ThreadWorkLogMetrics.detailIndent : 0)
        .padding(.top, 2)
        .padding(.bottom, 4)
        .task(id: "\(detailCacheKey)::\(isExpanded)") {
            guard isExpanded, needsLazyTurnItemFetch, fetchedDetailState == nil,
                  let loader = effectiveTurnItemDetailLoader else { return }
            await performTurnItemDetailLoad(key: detailCacheKey, activity: activity, forceRetry: false, loader: loader)
        }
    }

    @ViewBuilder
    private func standardExpandedDetails(isReasoning: Bool) -> some View {
        let resolvedCall = fetchedDetail?.callText ?? activity.callText
        // Image blocks are drawn, so the kept output prints without them.
        let kept = ThreadToolImageParser.output(detailText: activity.detail)
        let resolvedOutput = fetchedDetail?.outputText
            ?? (activity.outputOmitted ? nil : (kept == nil ? activity.detail : kept?.text))
        let resolvedExit = fetchedDetail?.exitCode ?? activity.exitCode
        let links = fetchedDetail?.links ?? []
        let images = toolImages(kept)

        if let calls = activity.extras?.codeCalls { ThreadCodeModeCallsView(calls: calls) }
        if !images.isEmpty {
            outputImagesStrip(images)
        }
        if !activity.searchResults.isEmpty {
            searchResultsSection(call: resolvedCall)
        } else {
            ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
                VStack(alignment: .leading, spacing: 6) {
                    if let call = resolvedCall, !isReasoning {
                        Text(call)
                            .font(ThreadWorkLogMetrics.detailFont)
                            .foregroundStyle(palette.foreground.color)
                            .textSelection(.enabled)
                    }
                    if let detail = resolvedOutput {
                        if isReasoning {
                            ThreadLiveReasoningText(liveItemID: activity.liveReasoningItemID, text: detail) { detail in
                                ThreadMarkdownRendererView(
                                    blocks: MarkdownBlockParser.parseCached(detail),
                                    isMutedProse: true,
                                    trailingFenceOpen: (activity.isStreaming || activity.lifecycle == .inProgress)
                                        && ThreadRichFenceRoute.endsInsideOpenFence(detail)
                                )
                                .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                            }
                        } else {
                            Text(detail)
                                .font(ThreadWorkLogMetrics.detailFont)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .textSelection(.enabled)
                        }
                    } else if needsLazyTurnItemFetch {
                        lazyDetailStatusView(hasImagesOrLinks: !images.isEmpty || !links.isEmpty)
                    }
                    if !links.isEmpty {
                        outputLinksList(links)
                    }
                    if let exitCode = resolvedExit, exitCode != 0 {
                        Text("exit \(exitCode)")
                            .font(ThreadWorkLogMetrics.detailFont)
                            .foregroundStyle(palette.danger.color)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.trailing, 8)
            }
        }
    }

    @ViewBuilder
    private func lazyDetailStatusView(hasImagesOrLinks: Bool) -> some View {
        switch fetchedDetailState {
        case .loading, .none:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text(GoatL10n.sourceText("Loading output…"))
                    .font(ThreadWorkLogMetrics.detailFont)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        case .loaded:
            if !hasImagesOrLinks {
                Text(GoatL10n.sourceText("No output."))
                    .font(ThreadWorkLogMetrics.detailFont)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        case .empty(let msg):
            lazyRetryRow(message: msg, isError: false)
        case .failed(let msg):
            lazyRetryRow(message: msg, isError: true)
        }
    }

    private func lazyRetryRow(message: String, isError: Bool) -> some View {
        HStack(spacing: 8) {
            Text(ThreadWorkLogL10n.detailState(message))
                .font(ThreadWorkLogMetrics.detailFont)
                .foregroundStyle(isError ? palette.danger.color : palette.foregroundMuted.color)
            if effectiveTurnItemDetailLoader != nil {
                Button(GoatL10n.sourceText("Retry")) {
                    triggerTurnItemDetailLoad(forceRetry: true)
                }
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .buttonStyle(.plain)
            }
        }
    }

    @ViewBuilder
    private func outputLinksList(_ links: [ThreadWorkItemOutputLink]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(links.enumerated()), id: \.offset) { _, link in
                Button {
                    switch ThreadFeedLink.classify(link.uri) {
                    case .web(let url): openURL(url)
                    case .file(let path, let line): openFeedFile?(path, line)
                    case .unsupported: break
                    }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "link")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(link.name)
                            .font(ThreadWorkLogMetrics.detailFont)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                .buttonStyle(.plain)
            }
        }
    }

    @ViewBuilder
    private func searchResultsSection(call: String?) -> some View {
        ThreadWorkSearchResultsView(
            kind: activity.kind,
            callText: call,
            results: activity.searchResults,
            fallbackDetail: activity.detail,
            openFeedFile: openFeedFile,
            openURL: { openURL($0) }
        )
    }

    @ViewBuilder
    private func screenCellDetails(_ sc: ThreadScreenCellData) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let note = sc.shownDiagnosticNote {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: sc.status == .blocked ? "hand.raised" : "exclamationmark.triangle")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(sc.status == .blocked ? palette.warning.color : palette.danger.color)
                    Text(note)
                        .font(.caption)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(palette.groupedCard.color))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
            let scImages = toolImages(ThreadToolImageParser.output(detailText: activity.detail))
            if !scImages.isEmpty {
                outputImagesStrip(scImages)
            }
            if !sc.receipts.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(sc.receipts.enumerated()), id: \.offset) { _, receipt in
                        HStack(spacing: 6) {
                            Text(receipt.action)
                                .font(ThreadWorkLogMetrics.detailFont.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                            if let target = receipt.target {
                                Text(target)
                                    .font(ThreadWorkLogMetrics.detailFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 0)
                            if let status = receipt.status {
                                Text(status)
                                    .font(.caption)
                                    .foregroundStyle(tertiaryInk)
                            }
                        }
                        if let detail = receipt.detail {
                            Text(detail)
                                .font(ThreadWorkLogMetrics.detailFont)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(2)
                        }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(palette.groupedCard.color))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
            if let engine = sc.shownEngineLabel, let reason = sc.engineReason {
                Text("\(engine) · \(reason)").font(.caption).foregroundStyle(tertiaryInk)
            }
            if let call = fetchedDetail?.callText, !call.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(call).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foreground.color).textSelection(.enabled)
            }
            if let out = fetchedDetail?.outputText, !out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(out).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
            }
            if let links = fetchedDetail?.links, !links.isEmpty { outputLinksList(links) }
            if needsLazyTurnItemFetch && fetchedDetail == nil { lazyDetailStatusView(hasImagesOrLinks: !scImages.isEmpty) }
        }
    }

    private func outputImagesStrip(_ images: [ThreadToolImage]) -> some View {
        ThreadToolImageStrip(images: images, loader: effectiveAttachmentLoader, threadRef: effectiveAttachmentThreadRef)
    }

    /// Screenshots from the screen cell, the fetched output and the kept output, each once.
    private func toolImages(_ kept: ThreadToolOutput?) -> [ThreadToolImage] {
        ThreadToolImage.merged(
            [
                (effectiveScreenCell?.images ?? []).map { .attachment($0) },
                (fetchedDetail?.images ?? []).map { ThreadToolImage($0) },
                ThreadWorkItemDetailCache.defaultForCurrentProcess?.toolImages(forKey: detailCacheKey)
                    ?? (localFetchKey == detailCacheKey ? localToolImages : []),
                kept?.images ?? [],
            ],
            drawsPaths: activity.lifecycle != .inProgress && activity.outcome != .failure
        )
    }

    @ViewBuilder
    private var inlineDiffContent: some View {
        if hasInlineWireDiff, let diff = activity.inlineDiff {
            ThreadInlineDiffView(
                unifiedDiff: diff,
                displayPath: inlineDisplayPath,
                onOpenFullDiff: openFullDiffAction
            )
        } else {
            Group {
                switch effectiveInlineDiffState {
                case .loaded(let patch, let displayPath, let lineCount, _):
                    ThreadInlineDiffView(
                        unifiedDiff: patch,
                        displayPath: displayPath ?? inlineDisplayPath,
                        precomputedLineCount: lineCount,
                        onOpenFullDiff: openFullDiffAction
                    )
                case .empty(let message, _):
                    ThreadInlineDiffNoteView(
                        message: message,
                        onRetry: { triggerInlineDiffLoad(forceRetry: true) },
                        onOpenFullDiff: openFullDiffAction
                    )
                case .failed(let message):
                    ThreadInlineDiffNoteView(
                        message: message,
                        onRetry: { triggerInlineDiffLoad(forceRetry: true) },
                        onOpenFullDiff: openFullDiffAction
                    )
                case .loading, .none:
                    ThreadInlineDiffLoadingView()
                }
            }
            .task(id: inlineDiffLoadKey) {
                switch effectiveInlineDiffState {
                case .none:
                    triggerInlineDiffLoad(forceRetry: false)
                case .empty(_, let awaitingTurnSettlement) where awaitingTurnSettlement && row.turnCheckpoint != nil:
                    triggerInlineDiffLoad(forceRetry: false)
                default:
                    break
                }
            }
        }
    }

    /// A failed provider error (`thread-work-log.tsx:1022-1109`): never expands, long-press copies.
    private var errorRow: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: ThreadWorkLogMetrics.iconGap) {
                ThreadWorkLogGlyphView(.symbol("exclamationmark.circle"), color: activity.isUsageLimit ? palette.warning.color : palette.danger.color)
                    .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
                Text(activity.displayLabel)
                    .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                    .foregroundStyle(activity.isUsageLimit ? palette.warning.color : palette.danger.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if isCopied {
                    Text(GoatL10n.sourceText("Copied"))
                        .goatFont(.badge, emphasized: true)
                        .foregroundStyle(palette.statusOnline.color)
                }
                Text(activity.createdAt, format: .dateTime.month(.abbreviated).day().hour().minute())
                    .font(.caption)
                    .foregroundStyle(tertiaryInk)
            }
            if !activity.isUsageLimit, let message = activity.detail {
                Text(message)
                    .font(ThreadWorkLogMetrics.labelFont)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            }
            if let log = activity.callText {
                Text(log)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .padding(.leading, ThreadWorkLogMetrics.detailIndent)
                    .padding(.top, 4)
            }
        }
        .padding(.vertical, 4)
        .modifier(ThreadWorkLogPressable(onTap: nil, onLongPress: copy))
        .accessibilityElement(children: .combine)
        .accessibilityHint(GoatL10n.sourceText("Long press to copy."))
        .accessibilityAction(named: GoatL10n.sourceText("Copy")) { copy() }
    }
}

