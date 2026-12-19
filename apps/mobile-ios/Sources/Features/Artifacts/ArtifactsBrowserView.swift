import SwiftUI

/// Native iOS Artifacts Browser matching RN `24pt` inset-grouped layout and Recessed Precision canon.
///
/// - Recessed floor (`palette.screen`) with single-layer `24pt` grouped section cards (`PHIL-01`).
/// - Silent default header with trailing monochrome search toggle (`PHIL-02`, `PHIL-03`).
/// - Complete `UX-STATE-01` coverage: loading skeleton, empty catalog / empty filter, error + Retry.
public struct ArtifactsBrowserView<PreviewContent: View>: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ArtifactsViewModel
    public let onBack: (() -> Void)?
    public let onSelectArtifact: ((GoatArtifactRecord) -> Void)?
    public let previewBuilder: (GoatArtifactRecord) -> PreviewContent

    public init(
        viewModel: ArtifactsViewModel,
        onBack: (() -> Void)? = nil,
        onSelectArtifact: ((GoatArtifactRecord) -> Void)? = nil,
        @ViewBuilder previewBuilder: @escaping (GoatArtifactRecord) -> PreviewContent
    ) {
        self.viewModel = viewModel
        self.onBack = onBack
        self.onSelectArtifact = onSelectArtifact
        self.previewBuilder = previewBuilder
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider().overlay(palette.hairlineColor)

            if viewModel.isSearchPresented {
                searchBar
            }

            if let error = viewModel.actionErrorMessage, !viewModel.artifacts.isEmpty {
                inlineNoticeBanner(message: error, isError: true) {
                    viewModel.dismissActionError()
                }
            } else if let status = viewModel.statusBannerMessage {
                inlineNoticeBanner(message: status, isError: false) {
                    viewModel.dismissStatusBanner()
                }
            }

            contentBody
        }
        .background(palette.screen.color)
        .sheet(
            isPresented: Binding(
                get: { onSelectArtifact == nil && viewModel.selectedArtifact != nil },
                set: { isPresented in
                    if !isPresented {
                        viewModel.closeViewer()
                    }
                }
            )
        ) {
            ArtifactViewerView(
                viewModel: viewModel,
                onBack: { viewModel.closeViewer() },
                previewBuilder: previewBuilder
            )
            .environment(\.goatPalette, palette)
        }
        .task(id: ObjectIdentifier(viewModel)) {
            if case .idle = viewModel.loadState {
                await viewModel.loadArtifacts()
            }
        }
    }

    // MARK: - Header & Search

    private var headerBar: some View {
        HStack(spacing: 10) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }

            HStack(spacing: 6) {
                Text("Artifacts")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)

                if case .loaded = viewModel.loadState, !viewModel.artifacts.isEmpty {
                    Text("\(viewModel.groups.totalCount)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }

            Spacer(minLength: 8)

            Button {
                viewModel.toggleSearchPresentation()
            } label: {
                Image(systemName: viewModel.isSearchPresented ? "xmark" : "magnifyingglass")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(
                        width: GoatTokens.Layout.headerActionButtonSize,
                        height: GoatTokens.Layout.headerActionButtonSize
                    )
                    .background(palette.groupedCard.color)
                    .clipShape(Circle())
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(viewModel.isSearchPresented ? "Close artifact search" : "Search artifacts")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
        .background(palette.screen.color)
    }

    private var searchBar: some View {
        GoatSearchField(
            "Search artifacts",
            text: Binding(
                get: { viewModel.searchQuery },
                set: { viewModel.searchQuery = $0 }
            )
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 10)
        .padding(.bottom, 4)
        .background(palette.screen.color)
    }

    // MARK: - Content Body (UX-STATE-01)

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading artifacts…", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load artifacts",
                message: message,
                retryTitle: "Retry",
                onRetry: {
                    Task { await viewModel.loadArtifacts() }
                }
            )
        case .loaded:
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    kindFilterRail

                    if viewModel.groups.isEmpty {
                        emptyCatalogState
                    } else {
                        if !viewModel.groups.pinned.isEmpty {
                            insetGroupedSection(
                                title: "Pinned",
                                records: viewModel.groups.pinned
                            )
                        }
                        if !viewModel.groups.recent.isEmpty {
                            insetGroupedSection(
                                title: "Recent",
                                records: viewModel.groups.recent
                            )
                        }
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 12)
            }
            .refreshable {
                await viewModel.refreshArtifacts()
            }
        }
    }

    private var kindFilterRail: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(GoatArtifactKindFilter.allCases) { filter in
                    GoatFilterChip(
                        filter.title,
                        count: filter == .all ? nil : nonZeroCount(for: filter),
                        isSelected: viewModel.selectedKind == filter
                    ) {
                        viewModel.selectedKind = filter
                    }
                }
            }
        }
    }

    private func nonZeroCount(for filter: GoatArtifactKindFilter) -> Int? {
        let count = viewModel.count(for: filter)
        return count > 0 ? count : nil
    }

    @ViewBuilder
    private var emptyCatalogState: some View {
        if viewModel.hasActiveFilters {
            GoatEmptyStateView(
                symbolName: "magnifyingglass",
                title: "No matching artifacts",
                subtitle: "No saved artifacts matched your current search or type filter.",
                actionTitle: "Clear filters",
                onAction: { viewModel.clearFilters() }
            )
            .frame(minHeight: 280)
        } else {
            GoatEmptyStateView(
                symbolName: "doc.text",
                title: "No artifacts yet",
                subtitle: "Pages, diagrams, charts and reports saved on \(viewModel.machineName) show up here.",
                actionTitle: "Refresh",
                onAction: {
                    Task { await viewModel.refreshArtifacts() }
                }
            )
            .frame(minHeight: 280)
        }
    }

    // MARK: - 24pt Inset-Grouped Section & Row

    private func insetGroupedSection(
        title: String,
        records: [GoatArtifactRecord]
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(GoatTokens.Typography.caption)
                .fontWeight(.semibold)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 6)

            VStack(spacing: 0) {
                ForEach(Array(records.enumerated()), id: \.element.id) { index, record in
                    artifactRow(record)

                    if index < records.count - 1 {
                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(height: GoatTokens.Layout.hairlineWidth)
                            .padding(.leading, 64)
                    }
                }
            }
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
    }

    private func artifactRow(_ record: GoatArtifactRecord) -> some View {
        Button {
            if let onSelectArtifact {
                onSelectArtifact(record)
            } else {
                Task { await viewModel.openArtifact(record) }
            }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: record.kind.sfSymbol)
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 38, height: 38)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 3) {
                    Text(record.title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)

                    Text(record.subtitleSummary(referenceDate: viewModel.referenceDate))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .goatTabularDigits()
                }

                Spacer(minLength: 8)

                if record.isStarred {
                    Image(systemName: "star.fill")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }

                if record.hasPinnedVersion {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }

                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(minHeight: 58)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(rowAccessibilityLabel(for: record))
        .accessibilityHint("Opens artifact viewer")
    }

    private func rowAccessibilityLabel(for record: GoatArtifactRecord) -> String {
        var suffixes: [String] = []
        if record.isStarred { suffixes.append("starred") }
        if record.hasPinnedVersion { suffixes.append("pinned") }
        let suffix = suffixes.isEmpty ? "" : ", " + suffixes.joined(separator: ", ")
        return "\(record.title), \(record.kind.displayLabel), version \(record.latestVersion), \(record.formattedRelativeTime(referenceDate: viewModel.referenceDate))\(suffix)"
    }

    private func inlineNoticeBanner(
        message: String,
        isError: Bool,
        onDismiss: @escaping () -> Void
    ) -> some View {
        HStack(spacing: 8) {
            Image(systemName: isError ? "exclamationmark.triangle" : "checkmark")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(isError ? palette.danger.color : palette.icon.color)

            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)

            Spacer(minLength: 8)

            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss notice")
        }
        .padding(.leading, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.trailing, 4)
        .padding(.vertical, 4)
        .background(palette.groupedCard.color)
    }
}

public extension ArtifactsBrowserView where PreviewContent == DefaultArtifactPreviewView {
    init(
        viewModel: ArtifactsViewModel,
        onBack: (() -> Void)? = nil,
        onSelectArtifact: ((GoatArtifactRecord) -> Void)? = nil
    ) {
        self.init(
            viewModel: viewModel,
            onBack: onBack,
            onSelectArtifact: onSelectArtifact
        ) { record in
            DefaultArtifactPreviewView(artifact: record)
        }
    }
}
