import SwiftUI

// MARK: - Flattened Lazy Row Model (`B18-THR-03`)

public enum PullRequestFilesSheetRow: Identifiable, Equatable, Sendable {
    case directory(groupIndex: Int, directory: String, collapsed: Bool)
    case file(DiffFileDetail)

    public var id: String {
        switch self {
        case .directory(let groupIndex, let directory, _):
            return "dir:\(groupIndex):\(directory)"
        case .file(let detail):
            return "file:\(detail.summary.path)"
        }
    }
}

// MARK: - Non-ScrollView Files Sheet Content (for ImageRenderer Snapshots & Sheet Body)

public struct PullRequestFilesSheetContentView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette

    public let files: [DiffFileDetail]
    public let viewedPaths: Set<String>
    public let supportsViewed: Bool
    public let hideTestFiles: Bool
    public let collapsedDirectories: Set<String>
    public let nextCursor: String?
    public let truncationNotice: String?
    public let isLoading: Bool
    public let isLoadingMore: Bool
    public let unavailableMessage: String?
    public let errorMessage: String?
    public let viewedError: String?
    public let onToggleDirectory: (String) -> Void
    public let onSelectFile: (DiffFileDetail) -> Void
    public let onShowTestFiles: () -> Void
    public let onLoadMore: () -> Void
    public let onToggleViewed: ((String) -> Void)?

    public init(
        files: [DiffFileDetail],
        viewedPaths: Set<String> = [],
        supportsViewed: Bool = true,
        hideTestFiles: Bool = false,
        collapsedDirectories: Set<String> = [],
        nextCursor: String? = nil,
        truncationNotice: String? = nil,
        isLoading: Bool = false,
        isLoadingMore: Bool = false,
        unavailableMessage: String? = nil,
        errorMessage: String? = nil,
        viewedError: String? = nil,
        onToggleDirectory: @escaping (String) -> Void = { _ in },
        onSelectFile: @escaping (DiffFileDetail) -> Void = { _ in },
        onShowTestFiles: @escaping () -> Void = {},
        onLoadMore: @escaping () -> Void = {},
        onToggleViewed: ((String) -> Void)? = nil
    ) {
        self.files = files; self.viewedPaths = viewedPaths; self.supportsViewed = supportsViewed
        self.hideTestFiles = hideTestFiles; self.collapsedDirectories = collapsedDirectories
        self.nextCursor = nextCursor; self.truncationNotice = truncationNotice
        self.isLoading = isLoading; self.isLoadingMore = isLoadingMore
        self.unavailableMessage = unavailableMessage; self.errorMessage = errorMessage
        self.viewedError = viewedError; self.onToggleDirectory = onToggleDirectory
        self.onSelectFile = onSelectFile; self.onShowTestFiles = onShowTestFiles; self.onLoadMore = onLoadMore
        self.onToggleViewed = onToggleViewed
    }

    private var visibleFiles: [DiffFileDetail] {
        guard hideTestFiles else { return files }
        return files.filter { !PullRequestFilterRules.isTestOrMockFile($0.summary.path) }
    }

    private var hiddenCount: Int { max(0, files.count - visibleFiles.count) }
    private var totalAdditions: Int { visibleFiles.reduce(0) { $0 + $1.summary.additions } }
    private var totalDeletions: Int { visibleFiles.reduce(0) { $0 + $1.summary.deletions } }

    private var summaryCaption: String {
        let count = visibleFiles.count
        let fileCountLabel: String = if count == 1 {
            hiddenCount > 0 ? localized("1 visible file") : localized("1 changed file")
        } else {
            hiddenCount > 0 ? localized("\(count) visible files") : localized("\(count) changed files")
        }
        let hiddenTestsLabel: String = if hideTestFiles {
            hiddenCount == 1 ? localized("1 test file hidden") : localized("\(hiddenCount) test files hidden")
        } else {
            localized("Test files included")
        }
        var parts = [fileCountLabel]
        if supportsViewed {
            let viewedCount = visibleFiles.filter { viewedPaths.contains($0.summary.path) }.count
            parts.append(localized("\(viewedCount) viewed"))
        }
        parts.append(hiddenTestsLabel)
        return parts.joined(separator: " \u{00B7} ")
    }

    /// Pure flattened row builder for `LazyVStack` so every directory header and file row
    /// materializes independently without eager nested `ForEach` allocation (`B18-THR-03`),
    /// deduplicating duplicate file paths defensively (`P1-5`).
    public static func buildLazyRows(
        files: [DiffFileDetail],
        hideTestFiles: Bool,
        collapsedDirectories: Set<String>
    ) -> [PullRequestFilesSheetRow] {
        var seenPaths = Set<String>()
        let uniqueFiles = files.filter { seenPaths.insert($0.summary.path).inserted }
        let visible = hideTestFiles
            ? uniqueFiles.filter { !PullRequestFilterRules.isTestOrMockFile($0.summary.path) }
            : uniqueFiles
        let groups = PullRequestFilterRules.groupFilesByDirectory(visible)
        var rows: [PullRequestFilesSheetRow] = []
        rows.reserveCapacity(groups.count + visible.count)
        for (groupIndex, group) in groups.enumerated() {
            let isCollapsed = collapsedDirectories.contains(group.directory)
            rows.append(.directory(groupIndex: groupIndex, directory: group.directory, collapsed: isCollapsed))
            if !isCollapsed {
                for file in group.files {
                    rows.append(.file(file))
                }
            }
        }
        return rows
    }

    public var body: some View {
        let lazyRows = Self.buildLazyRows(
            files: files,
            hideTestFiles: hideTestFiles,
            collapsedDirectories: collapsedDirectories
        )
        return LazyVStack(alignment: .leading, spacing: 0) {
            if let unavailableMessage {
                Text(unavailableMessage)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 16)
            } else {
                if let errorMessage, !errorMessage.isEmpty {
                    Text(errorMessage)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.bottom, 8)
                }

                if isLoading && files.isEmpty {
                    HStack(spacing: 10) {
                        ProgressView().tint(palette.primary.color)
                        Text(localized("Loading changed files…"))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .padding(.vertical, 20)
                } else if !files.isEmpty {
                    HStack(spacing: 8) {
                        Text(summaryCaption)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .frame(maxWidth: .infinity, alignment: .leading)
                        PullRequestDiffStatsView(additions: totalAdditions, deletions: totalDeletions, compact: true)
                    }
                    .padding(.vertical, 8)

                    if visibleFiles.isEmpty && hiddenCount > 0 {
                        onlyTestsEmptyState
                    } else {
                        ForEach(lazyRows) { row in
                            switch row {
                            case .directory(_, let directory, let isCollapsed):
                                directoryHeader(directory, collapsed: isCollapsed)
                            case .file(let file):
                                fileRow(file)
                            }
                        }
                    }
                } else if !isLoading && errorMessage == nil {
                    Text(localized("No text changes available."))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.vertical, 20)
                }

                footerSection
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 20)
    }

    private var onlyTestsEmptyState: some View {
        VStack(spacing: 10) {
            Text(nextCursor != nil ? localized("No non-test files loaded yet") : localized("Only test files changed"))
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text(localized("Test files are hidden from this review."))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            GoatPrimaryButton(localized("Show test files")) {
                onShowTestFiles()
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 24)
    }

    private func directoryHeader(_ directory: String, collapsed: Bool) -> some View {
        let label = directory.isEmpty ? localized("Repository root") : directory
        return Button {
            onToggleDirectory(directory)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: collapsed ? "chevron.right" : "chevron.down")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 12)
                Image(systemName: "folder")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                Text(label)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.top, 14)
            .padding(.bottom, 6)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func fileRow(_ file: DiffFileDetail) -> some View {
        let summary = file.summary
        let isViewed = viewedPaths.contains(summary.path)
        let basename = PullRequestFilterRules.fileBasename(for: summary.path)
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button {
                    onSelectFile(file)
                } label: {
                    HStack(spacing: 10) {
                        GoatFileEntryGlyph(path: summary.path, kind: .file, size: 20)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(basename)
                                .font(GoatTokens.Typography.rowTitle)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(2)
                                .multilineTextAlignment(.leading)
                            if let oldPath = summary.oldPath, !oldPath.isEmpty, oldPath != summary.path {
                                Text(localized("Renamed from \(oldPath)"))
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)

                        PullRequestDiffStatsView(additions: summary.additions, deletions: summary.deletions, compact: true)

                        if !(supportsViewed && onToggleViewed != nil), isViewed {
                            Image(systemName: "checkmark.circle.fill")
                                .font(.system(size: 17, weight: .medium))
                                .foregroundStyle(palette.statusOnline.color)
                        }

                        Image(systemName: "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                    .padding(.vertical, 10)
                    .frame(minHeight: 52)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(
                    isViewed
                        ? localized("View diff for \(summary.path), \(summary.additions) additions, \(summary.deletions) deletions, viewed")
                        : localized("View diff for \(summary.path), \(summary.additions) additions, \(summary.deletions) deletions")
                )

                if supportsViewed, let onToggleViewed {
                    Button {
                        onToggleViewed(summary.path)
                    } label: {
                        Image(systemName: isViewed ? "checkmark.circle.fill" : "circle")
                            .font(.system(size: 18, weight: .medium))
                            .foregroundStyle(isViewed ? palette.statusOnline.color : palette.iconMuted.color)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isViewed ? localized("Mark \(basename) unviewed") : localized("Mark \(basename) viewed"))
                }
            }

            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    @ViewBuilder
    private var footerSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            if nextCursor != nil {
                GoatSecondaryButton(
                    isLoadingMore ? localized("Loading…") : (errorMessage != nil ? localized("Retry loading files") : localized("Load more files")),
                    isFullWidth: true,
                    isDisabled: isLoadingMore
                ) {
                    onLoadMore()
                }
                .padding(.top, 12)
            }
            if let viewedError, !viewedError.isEmpty {
                Text(viewedError)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }
            if let truncationNotice, !truncationNotice.isEmpty {
                Text(truncationNotice)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.top, 8)
            }
        }
    }
}

// MARK: - Presented Form Sheet (`PullRequestFiles`)

public struct PullRequestFilesSheetView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let params: GoatPullRequestDiffParams
    public let coordinator: PullRequestCoordinatorStore

    @State private var files: [DiffFileDetail] = []
    @State private var nextCursor: String?
    @State private var truncationNotice: String?
    @State private var viewedPaths: Set<String> = []
    @State private var confirmedViewedPaths: Set<String> = []
    @State private var pendingViewedOverrides: [String: (desired: Bool, generation: UInt64)] = [:]
    @State private var viewedMutationGeneration: UInt64 = 0
    @State private var lastAppliedViewedGeneration: UInt64 = 0
    @State private var supportsViewed = true
    @State private var unavailableMessage: String?
    @State private var collapsedDirectories: Set<String> = []
    @State private var isLoading = false
    @State private var isLoadingMore = false
    @State private var errorMessage: String?
    @State private var viewedError: String?

    public init(params: GoatPullRequestDiffParams, coordinator: PullRequestCoordinatorStore) {
        self.params = params
        self.coordinator = coordinator
    }

    private var subtitle: String {
        let suffix = params.commit.map { String($0.prefix(7)) } ?? params.target.repository
        return "#\(params.target.number) \u{00B7} \(suffix)"
    }

    public var body: some View {
        VStack(spacing: 0) {
            sheetHeader
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
            ScrollView {
                PullRequestFilesSheetContentView(
                    files: files,
                    viewedPaths: viewedPaths,
                    supportsViewed: supportsViewed,
                    hideTestFiles: coordinator.preferences.hideTestFiles,
                    collapsedDirectories: collapsedDirectories,
                    nextCursor: nextCursor,
                    truncationNotice: truncationNotice,
                    isLoading: isLoading,
                    isLoadingMore: isLoadingMore,
                    unavailableMessage: unavailableMessage,
                    errorMessage: errorMessage,
                    viewedError: viewedError,
                    onToggleDirectory: { dir in
                        if collapsedDirectories.remove(dir) == nil {
                            collapsedDirectories.insert(dir)
                        }
                    },
                    onSelectFile: { file in
                        selectFile(file.summary.path)
                    },
                    onShowTestFiles: {
                        coordinator.preferences.setHideTestFiles(false)
                    },
                    onLoadMore: {
                        Task { await loadMore() }
                    },
                    onToggleViewed: { path in
                        Task { await toggleViewed(path: path) }
                    }
                )
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDetents([.fraction(0.6), .large])
        .presentationDragIndicator(.visible)
        #endif
        .task { await loadInitial() }
    }

    private var sheetHeader: some View {
        HStack(spacing: 10) {
            Button {
                closeSheet()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(localized("Close"))

            VStack(alignment: .leading, spacing: 1) {
                Text(localized("Changed files"))
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(subtitle)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .goatTabularDigits()
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Menu {
                Button {
                    coordinator.preferences.setHideTestFiles(!coordinator.preferences.hideTestFiles)
                } label: {
                    Label(
                        localized("Hide test files"),
                        systemImage: coordinator.preferences.hideTestFiles ? "checkmark" : "line.3.horizontal.decrease"
                    )
                }
            } label: {
                Image(systemName: "line.3.horizontal.decrease")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(coordinator.preferences.hideTestFiles ? palette.focus.color : palette.icon.color)
                    .goatMinTouchTarget()
            }
            .accessibilityLabel(localized("Review files"))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func closeSheet() {
        if let navigator, !navigator.presentations.isEmpty {
            navigator.dismissPresentation()
        } else {
            dismiss()
        }
    }

    private func selectFile(_ path: String) {
        coordinator.requestFileJump(for: params.target, path: path)
        let alreadyOnFile = navigator?.path.last?.name == .pullRequestFile
        closeSheet()
        if !alreadyOnFile {
            navigator?.navigate(
                .pullRequestFile(
                    GoatPullRequestFileParams(target: params.target, commit: params.commit, path: path)
                )
            )
        }
    }

    private func loadInitial() async {
        isLoading = true
        errorMessage = nil
        viewedError = nil
        let viewedGenAtStart = viewedMutationGeneration
        defer { isLoading = false }
        if params.commit != nil {
            supportsViewed = false
        }
        if let detail = try? await coordinator.client.loadPullRequestDetailV2(target: params.target) {
            if !detail.capabilities.diff {
                unavailableMessage = GoatL10n.sourceText("Changed files aren’t available on this host.")
                return
            }
            supportsViewed = params.commit == nil && detail.capabilities.canToggleFilesViewed
        }
        do {
            let page = try await coordinator.client.loadPullRequestDiff(
                target: params.target,
                commit: params.commit,
                cursor: nil
            )
            var seenInitial = Set<String>()
            files = page.files.filter { seenInitial.insert($0.summary.path).inserted }
            nextCursor = page.nextCursor
            truncationNotice = page.truncationNotice
        } catch {
            errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(
                error,
                fallback: GoatL10n.sourceText("Could not load changed files.")
            )
        }
        if supportsViewed {
            do {
                let serverPaths = try await coordinator.client.loadPullRequestFilesViewed(target: params.target)
                if viewedMutationGeneration == viewedGenAtStart {
                    confirmedViewedPaths = serverPaths
                    viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
                }
            } catch {
                viewedError = ReviewAndDecisionsFormatting.actionErrorMessage(
                    error,
                    fallback: GoatL10n.sourceText("Could not load viewed state.")
                )
            }
        }
    }

    private func loadMore() async {
        guard let cursor = nextCursor, !isLoadingMore else { return }
        isLoadingMore = true
        errorMessage = nil
        defer { isLoadingMore = false }
        do {
            let page = try await coordinator.client.loadPullRequestDiff(
                target: params.target,
                commit: params.commit,
                cursor: cursor
            )
            let existing = Set(files.map(\.summary.path))
            files.append(contentsOf: page.files.filter { !existing.contains($0.summary.path) })
            nextCursor = page.nextCursor
            if let notice = page.truncationNotice, !notice.isEmpty {
                truncationNotice = notice
            }
        } catch {
            errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(
                error,
                fallback: GoatL10n.sourceText("Could not load more files.")
            )
        }
    }

    private func toggleViewed(path: String) async {
        guard supportsViewed else { return }
        let nextViewed = !viewedPaths.contains(path)
        viewedMutationGeneration &+= 1
        let generation = viewedMutationGeneration
        pendingViewedOverrides[path] = (desired: nextViewed, generation: generation)
        viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
        viewedError = nil
        do {
            let serverPaths = try await coordinator.client.setPullRequestFilesViewed(
                target: params.target,
                updates: [path: nextViewed]
            )
            if pendingViewedOverrides[path]?.generation == generation {
                pendingViewedOverrides.removeValue(forKey: path)
            }
            if generation >= lastAppliedViewedGeneration {
                lastAppliedViewedGeneration = generation
                confirmedViewedPaths = serverPaths
            }
            viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
            coordinator.bumpRefresh(for: params.target)
        } catch {
            if pendingViewedOverrides[path]?.generation == generation {
                pendingViewedOverrides.removeValue(forKey: path)
                viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
            }
            viewedError = ReviewAndDecisionsFormatting.actionErrorMessage(
                error,
                fallback: GoatL10n.sourceText("Could not update viewed state.")
            )
        }
    }

    private func applyPendingViewedOverrides(to base: Set<String>) -> Set<String> {
        guard !pendingViewedOverrides.isEmpty else { return base }
        var merged = base
        for (path, override) in pendingViewedOverrides {
            if override.desired {
                merged.insert(path)
            } else {
                merged.remove(path)
            }
        }
        return merged
    }
}
