import SwiftUI

/// Primary Media Studio surface with active jobs progress, 2-column gallery grid,
/// preview detail sheet, export feedback, delete confirmation, and generate sheet.
public struct MediaStudioScreen: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: MediaStudioViewModel
    private let onBack: (() -> Void)?

    private let gridColumns = [
        GridItem(.flexible(), spacing: 12),
        GridItem(.flexible(), spacing: 12),
    ]

    public init(
        client: any MediaStudioClientProtocol,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: MediaStudioViewModel(client: client))
        self.onBack = onBack
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            filterBar
            Divider().overlay(palette.border.color)

            if let banner = viewModel.actionBanner {
                bannerView(banner)
            }

            contentBody
        }
        .background(palette.screen.color)
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
        .sheet(item: $viewModel.selectedAssetForPreview) { asset in
            MediaAssetPreviewSheet(
                asset: asset,
                isDeleting: isDeletingAsset(asset.assetId),
                onExport: {
                    Task { _ = await viewModel.exportAsset(assetId: asset.assetId) }
                },
                onRequestDelete: {
                    viewModel.requestDeleteConfirmation(for: asset)
                },
                onClose: {
                    viewModel.closePreview()
                }
            )
            .environment(\.goatPalette, palette)
            .confirmationDialog(
                "Delete \(asset.kind.label.lowercased()) asset?",
                isPresented: deleteConfirmationBinding(for: asset.assetId),
                titleVisibility: .visible
            ) {
                Button("Delete Asset", role: .destructive) {
                    let targetId = asset.assetId
                    let capturedPending = viewModel.deleteConfirmation.pendingAsset
                    let capturedEpoch = viewModel.deleteConfirmationEpoch
                    Task {
                        _ = await viewModel.confirmDeleteAsset(
                            expectedAssetId: targetId,
                            capturedAsset: capturedPending,
                            confirmationEpoch: capturedEpoch
                        )
                    }
                }
                Button("Cancel", role: .cancel) {
                    viewModel.cancelDeleteConfirmation()
                }
            } message: {
                Text("This removes \"\(asset.prompt ?? asset.assetId)\" (\(asset.assetId)) from Media Studio and evicts its local preview cache.")
            }
        }
        .sheet(isPresented: $viewModel.isGenerateSheetPresented) {
            MediaGenerateSheet(
                draft: $viewModel.generationDraft,
                isSubmitting: viewModel.isSubmittingJob,
                errorMessage: viewModel.generationErrorMessage,
                onSubmit: {
                    Task { _ = await viewModel.enqueueGeneration() }
                },
                onCancel: {
                    viewModel.closeGenerateSheet()
                }
            )
            .environment(\.goatPalette, palette)
        }
    }

    private func deleteConfirmationBinding(for assetId: String) -> Binding<Bool> {
        Binding(
            get: { viewModel.deleteConfirmation.pendingAssetId == assetId },
            set: { isPresented in
                if !isPresented {
                    viewModel.cancelDeleteConfirmation()
                }
            }
        )
    }

    private func isDeletingAsset(_ assetId: String) -> Bool {
        if case .deleting(let deletingId) = viewModel.deleteConfirmation {
            return deletingId == assetId
        }
        return false
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }

            VStack(alignment: .leading, spacing: 2) {
                Text("Media Studio")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                if viewModel.cacheStats.entryCount > 0 {
                    Text("Cache \(viewModel.cacheStats.entryCount)/\(viewModel.cacheStats.maxEntries) · \(MediaByteFormatter.format(viewModel.cacheStats.totalBytes))")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }

            Spacer()

            Button {
                viewModel.openGenerateSheet()
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Generate media")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    private var filterBar: some View {
        VStack(spacing: 8) {
            GoatSearchField(
                "Search prompts, models, or IDs",
                text: Binding(
                    get: { viewModel.filter.query },
                    set: { next in
                        viewModel.filter.query = next
                        viewModel.scheduleFilterLoad()
                    }
                )
            )

            // Unified secondary filter grammar: monochrome dropdown menus (`PHIL-05`, zero mixed pill soup).
            HStack(spacing: 8) {
                Menu {
                    Button {
                        viewModel.filter.kind = nil
                        viewModel.scheduleFilterLoad()
                    } label: {
                        if viewModel.filter.kind == nil {
                            Label("All Types", systemImage: "checkmark")
                        } else {
                            Text("All Types")
                        }
                    }
                    ForEach(MediaAssetKind.allCases, id: \.self) { kind in
                        Button {
                            viewModel.filter.kind = kind
                            viewModel.scheduleFilterLoad()
                        } label: {
                            if viewModel.filter.kind == kind {
                                Label(kind.label, systemImage: "checkmark")
                            } else {
                                Text(kind.label)
                            }
                        }
                    }
                } label: {
                    filterMenuLabel(
                        title: viewModel.filter.kind?.label ?? "All Types",
                        isNonDefault: viewModel.filter.kind != nil
                    )
                }
                .accessibilityLabel("Filter media kind: \(viewModel.filter.kind?.label ?? "All Types")")

                Menu {
                    Button {
                        viewModel.filter.source = nil
                        viewModel.scheduleFilterLoad()
                    } label: {
                        if viewModel.filter.source == nil {
                            Label("All Sources", systemImage: "checkmark")
                        } else {
                            Text("All Sources")
                        }
                    }
                    ForEach(MediaAssetSource.allCases, id: \.self) { source in
                        Button {
                            viewModel.filter.source = source
                            viewModel.scheduleFilterLoad()
                        } label: {
                            if viewModel.filter.source == source {
                                Label(source.label, systemImage: "checkmark")
                            } else {
                                Text(source.label)
                            }
                        }
                    }
                } label: {
                    filterMenuLabel(
                        title: viewModel.filter.source?.label ?? "All Sources",
                        isNonDefault: viewModel.filter.source != nil
                    )
                }
                .accessibilityLabel("Filter media source: \(viewModel.filter.source?.label ?? "All Sources")")

                Spacer(minLength: 0)

                if !viewModel.filter.isDefault {
                    Button("Clear") {
                        viewModel.filter = MediaGalleryFilter()
                        viewModel.scheduleFilterLoad()
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .buttonStyle(.plain)
                    .goatMinTouchTarget()
                    .accessibilityLabel("Clear media filters")
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 10)
    }

    private func filterMenuLabel(title: String, isNonDefault: Bool) -> some View {
        HStack(spacing: 5) {
            Text(title)
                .font(GoatTokens.Typography.pill)
                .lineLimit(1)
            Image(systemName: "chevron.down")
                .font(.system(size: 11, weight: .semibold))
        }
        .foregroundStyle(isNonDefault ? palette.primaryForeground.color : palette.foreground.color)
        .padding(.horizontal, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(isNonDefault ? palette.primary.color : palette.groupedCard.color)
        .clipShape(Capsule())
    }

    private func bannerView(_ banner: MediaStudioActionBanner) -> some View {
        HStack(spacing: 8) {
            Circle()
                .fill(bannerColor(banner.tone))
                .frame(width: 7, height: 7)
            Text(banner.message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
            Spacer()
            Button {
                viewModel.dismissBanner()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss notice")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 6)
        .background(palette.groupedCard.color)
    }

    private func bannerColor(_ tone: MediaStudioActionBanner.Tone) -> Color {
        switch tone {
        case .neutral:
            return palette.iconMuted.color
        case .success:
            return palette.statusOnline.color
        case .warning:
            return palette.warning.color
        case .danger:
            return palette.danger.color
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading Media Studio", rowCount: 3)
        case .offline(let message):
            GoatErrorStateView(
                symbolName: "wifi.slash",
                title: "Media Studio offline",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load Media Studio",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            let galleryAssets = viewModel.filteredAssets
            if galleryAssets.isEmpty && viewModel.activeJobs.isEmpty {
                GoatEmptyStateView(
                    symbolName: "photo.on.rectangle.angled",
                    title: viewModel.filter.isDefault ? "No media yet" : "No matching media",
                    subtitle: viewModel.filter.isDefault
                        ? "Generate an image, video, or audio asset to populate your Media Studio gallery."
                        : "Clear the search or kind/source filters to browse all assets.",
                    actionTitle: viewModel.filter.isDefault ? "Generate media" : "Clear filters",
                    onAction: {
                        if viewModel.filter.isDefault {
                            viewModel.openGenerateSheet()
                        } else {
                            Task { await viewModel.clearFilters() }
                        }
                    }
                )
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if !viewModel.activeJobs.isEmpty {
                            MediaActiveJobsSection(jobs: viewModel.activeJobs) { jobId in
                                Task { _ = await viewModel.cancelJob(jobId: jobId) }
                            }
                        }

                        if !galleryAssets.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text("Gallery")
                                        .font(GoatTokens.Typography.sectionTitle)
                                        .foregroundStyle(palette.foreground.color)
                                    Text("\(galleryAssets.count)")
                                        .font(GoatTokens.Typography.badge)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .goatTabularDigits()
                                    Spacer()
                                }

                                LazyVGrid(columns: gridColumns, spacing: 12) {
                                    ForEach(galleryAssets) { asset in
                                        MediaAssetGridCard(asset: asset) {
                                            viewModel.openPreview(for: asset)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await viewModel.load()
                }
            }
        }
    }
}
