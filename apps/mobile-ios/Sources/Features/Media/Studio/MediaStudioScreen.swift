import SwiftUI

/// Primary Media Studio screen rebuilt 1:1 to RN `MobileMediaStudioScreen.tsx` and `Stack.tsx:675-681`.
public struct MediaStudioScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @State private var viewModel: MediaStudioViewModel

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }
    private let onOpenProviderAccounts: (() -> Void)?
    private let onBack: (() -> Void)?

    public init(
        environmentId: String = "env-mac-studio",
        client: any MediaStudioClientProtocol,
        onOpenProviderAccounts: (() -> Void)? = nil,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(
            initialValue: MediaStudioViewModel(environmentId: environmentId, client: client)
        )
        self.onOpenProviderAccounts = onOpenProviderAccounts
        self.onBack = onBack
    }

    /// Initializer accepting a pre-configured `MediaStudioViewModel` (for previews, tests, and snapshot renders).
    public init(
        viewModel: MediaStudioViewModel,
        onOpenProviderAccounts: (() -> Void)? = nil,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: viewModel)
        self.onOpenProviderAccounts = onOpenProviderAccounts
        self.onBack = onBack
    }

    /// RN `--color-screen` for Media Studio (`#FBFCFD` Light gallery floor / `#0B0B0D` Dark).
    private var studioCanvasColor: Color {
        RNWorkspaceSurfaces.isDark(palette) ? palette.screen.color : GoatHexColor(hex: 0xFBFCFD).color
    }

    private var studioCardAltColor: Color {
        RNWorkspaceSurfaces.cardAlt(for: palette)
    }

    public var body: some View {
        Group {
            if viewModel.status == .notAttached {
                disconnectedHostView
            } else {
                connectedStudioView
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(studioCanvasColor.ignoresSafeArea())
        .navigationTitle(
            viewModel.isPickingReference
                ? MediaL10n.chooseImage(locale: effectiveLocale)
                : MediaL10n.title(locale: effectiveLocale)
        )
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            if let onBack {
                ToolbarItem(placement: .cancellationAction) {
                    Button(action: onBack) {
                        Image(systemName: "chevron.left")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel(MediaL10n.back(locale: effectiveLocale))
                }
            }
            if viewModel.status != .notAttached {
                if viewModel.isPickingReference {
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            viewModel.cancelPickingFromLibrary()
                        } label: {
                            Image(systemName: "xmark")
                                .font(.body.weight(.medium))
                                .foregroundStyle(palette.icon.color)
                        }
                        .accessibilityLabel(MediaL10n.cancel(locale: effectiveLocale))
                    }
                } else if viewModel.hasProviders {
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            viewModel.isProvidersSheetPresented = true
                        } label: {
                            Image(systemName: "slider.horizontal.3")
                                .font(.body.weight(.medium))
                                .foregroundStyle(palette.icon.color)
                        }
                        .accessibilityLabel(MediaL10n.providers(locale: effectiveLocale))
                    }
                }
            }
        }
        .modifier(AIDataConsentPrompt(scope: viewModel.aiDataScope))
        .task {
            await viewModel.loadInitial()
        }
        .task(id: viewModel.hasRunningJobs) {
            guard viewModel.hasRunningJobs else { return }
            while !Task.isCancelled && viewModel.hasRunningJobs {
                try? await Task.sleep(for: .seconds(1))
                viewModel.tickClock()
            }
        }
        .task(id: viewModel.status == .ready) {
            guard viewModel.status == .ready else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(60))
                viewModel.refreshIfStale()
            }
        }
        .onChange(of: scenePhase) { _, next in
            if next == .active {
                viewModel.refreshIfStale()
            }
        }
        .sheet(isPresented: $viewModel.isProvidersSheetPresented) {
            MediaStudioProvidersSheet(viewModel: viewModel) {
                viewModel.isProvidersSheetPresented = false
            }
            .environment(\.goatPalette, palette)
        }
        .sheet(item: $viewModel.activeOptionSheet) { option in
            MediaStudioOptionsSheet(viewModel: viewModel, option: option) {
                viewModel.activeOptionSheet = nil
            }
            .environment(\.goatPalette, palette)
        }
        .sheet(isPresented: $viewModel.isMaskCanvasPresented) {
            if let reference = viewModel.primaryMaskReference {
                MediaStudioMaskCanvasSheet(viewModel: viewModel, reference: reference) {
                    viewModel.isMaskCanvasPresented = false
                }
                .environment(\.goatPalette, palette)
            }
        }
        .modifier(MediaStudioViewerPresentation(viewModel: viewModel))
    }

    // MARK: - Disconnected / Not-Attached State (`MobileMediaStudioScreen.tsx:112-129`)

    private var disconnectedHostView: some View {
        VStack(spacing: 12) {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(studioCardAltColor)
                .frame(width: 48, height: 48)
                .overlay(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .overlay {
                    Image(systemName: "photo")
                        .font(.title3)
                        .foregroundStyle(palette.iconMuted.color)
                }

            Text(MediaL10n.connectHostTitle(locale: effectiveLocale))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)

            Text(MediaL10n.connectHostMessage(locale: effectiveLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    // MARK: - Connected Studio Content

    private var connectedStudioView: some View {
        VStack(spacing: 0) {
            filterRow
            galleryScrollView
            MediaStudioPromptCapsule(
                viewModel: viewModel,
                onConnectKey: connectKeyAction,
                onPickFromLibrary: {
                    viewModel.beginPickingFromLibrary()
                }
            )
        }
    }

    private var connectKeyAction: (() -> Void)? {
        if viewModel.hasProviders {
            return { viewModel.isProvidersSheetPresented = true }
        }
        return onOpenProviderAccounts
    }

    private var filterRow: some View {
        HStack(spacing: 8) {
            ForEach(MediaLibraryFilter.allCases) { filter in
                let selected = viewModel.filter == filter
                Button {
                    viewModel.setFilter(filter)
                } label: {
                    Text(MediaL10n.filterLabel(filter, locale: effectiveLocale))
                        .font(.subheadline.weight(selected ? .semibold : .regular))
                        .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(selected ? studioCardAltColor : Color.clear)
                        .clipShape(Capsule())
                        .overlay(
                            Capsule()
                                .strokeBorder(
                                    selected ? palette.foreground.color : Color.clear,
                                    lineWidth: GoatTokens.Layout.borderWidth
                                )
                        )
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
    }

    private var galleryScrollView: some View {
        ScrollView {
            VStack(spacing: 8) {
                if !viewModel.pendingJobs.isEmpty {
                    pendingJobsGrid
                }

                if viewModel.status == .error || viewModel.errorMessage != nil {
                    errorCard
                }

                if (viewModel.status == .loading || viewModel.status == .idle) && viewModel.items.isEmpty {
                    MediaStudioSkeletonGrid()
                }

                if viewModel.status == .ready && viewModel.items.isEmpty && viewModel.pendingJobs.isEmpty {
                    emptyStateView
                }

                if !viewModel.items.isEmpty {
                    masonryGrid
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 16)
        }
        .refreshable {
            await viewModel.refresh()
        }
    }

    private var pendingJobsGrid: some View {
        let columns = [
            GridItem(.flexible(), spacing: 8),
            GridItem(.flexible(), spacing: 8),
        ]
        return LazyVGrid(columns: columns, spacing: 8) {
            ForEach(viewModel.pendingJobs) { job in
                MediaStudioPendingTile(
                    job: job,
                    nowMs: viewModel.nowMs,
                    onCancel: { viewModel.cancelJob(id: job.id) },
                    onRetry: { _ = viewModel.retryJob(id: job.id) },
                    onDismiss: { viewModel.dismissJob(id: job.id) }
                )
            }
        }
    }

    private var errorCard: some View {
        VStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle")
                .font(.title3)
                .foregroundStyle(palette.iconMuted.color)

            Text(MediaL10n.loadFailedTitle(locale: effectiveLocale))
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)

            Text(MediaL10n.loadFailedMessage(locale: effectiveLocale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)

            Button {
                Task { await viewModel.refresh() }
            } label: {
                Text(MediaL10n.retry(locale: effectiveLocale))
                    .font(.caption.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(palette.card.color)
                    .clipShape(Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
            }
            .buttonStyle(.plain)
            .padding(.top, 2)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 20)
        .padding(.vertical, 24)
        .background(studioCardAltColor)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.vertical, 8)
    }

    private var emptyStateView: some View {
        VStack(spacing: 10) {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(studioCardAltColor)
                .frame(width: 48, height: 48)
                .overlay(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .overlay {
                    Image(systemName: "photo")
                        .font(.title3)
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.bottom, 2)

            Text(
                viewModel.isFiltered
                    ? MediaL10n.emptyFilteredTitle(locale: effectiveLocale)
                    : MediaL10n.emptyTitle(locale: effectiveLocale)
            )
                .font(.headline)
                .foregroundStyle(palette.foreground.color)

            Text(
                viewModel.isFiltered
                    ? MediaL10n.emptyFilteredMessage(locale: effectiveLocale)
                    : MediaL10n.emptyMessage(locale: effectiveLocale)
            )
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.center)

            if viewModel.isFiltered {
                Button {
                    viewModel.setFilter(.all)
                } label: {
                    Text(MediaL10n.showAll(locale: effectiveLocale))
                        .font(.footnote.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .background(studioCardAltColor)
                        .clipShape(Capsule())
                        .overlay(
                            Capsule()
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
                .buttonStyle(.plain)
                .padding(.top, 4)
            } else {
                MediaStudioCenteredWrapLayout(spacing: 8) {
                    ForEach(MediaL10n.starterPrompts(locale: effectiveLocale), id: \.self) { prompt in
                        Button {
                            viewModel.applyStarterPrompt(prompt)
                        } label: {
                            Text(prompt)
                                .font(.footnote)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .padding(.horizontal, 14)
                                .padding(.vertical, 8)
                                .background(studioCardAltColor)
                                .clipShape(Capsule())
                                .overlay(
                                    Capsule()
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.top, 4)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 48)
    }

    private var masonryGrid: some View {
        let columns = viewModel.masonryColumns
        let lastItemId = viewModel.items.last?.id
        return HStack(alignment: .top, spacing: 8) {
            ForEach(Array(columns.enumerated()), id: \.offset) { _, column in
                LazyVStack(spacing: 8) {
                    ForEach(column) { item in
                        MediaStudioTile(
                            item: item,
                            urlGeneration: viewModel.mediaURLGeneration,
                            resolveURL: { path in await viewModel.resolveFileURL(path: path) }
                        ) {
                            viewModel.handleTileTap(item)
                        }
                        .onAppear {
                            if item.id == lastItemId {
                                Task { await viewModel.loadMore() }
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity)
            }
        }
    }
}

/// Presents `MediaStudioViewer` full-screen over the studio (`fullScreenCover` on iOS, `sheet` on macOS).
private struct MediaStudioViewerPresentation: ViewModifier {
    @Bindable var viewModel: MediaStudioViewModel

    private var isPresented: Binding<Bool> {
        Binding(
            get: { viewModel.viewerItemId != nil },
            set: { next in
                if !next { viewModel.viewerItemId = nil }
            }
        )
    }

    func body(content: Content) -> some View {
        #if os(iOS)
        content.fullScreenCover(isPresented: isPresented) {
            viewerContent
        }
        #else
        content.sheet(isPresented: isPresented) {
            viewerContent
        }
        #endif
    }

    @ViewBuilder
    private var viewerContent: some View {
        if let initialId = viewModel.viewerItemId {
            MediaStudioViewer(
                items: viewModel.items,
                initialId: initialId,
                capabilities: viewModel.capabilities,
                urlGeneration: viewModel.mediaURLGeneration,
                findItem: { id in viewModel.item(withId: id) },
                resolveURL: { path in await viewModel.resolveFileURL(path: path) },
                onShareFile: { item in try await viewModel.prepareShareFile(for: item) },
                onClose: { viewModel.viewerItemId = nil },
                onToggleSaved: { item in
                    Task { await viewModel.toggleSaved(itemId: item.id) }
                },
                onDelete: { item in
                    _ = viewModel.deleteFromViewer(item)
                },
                onEdit: { item in
                    viewModel.applyEditFromViewer(item)
                },
                onReuse: { item in
                    viewModel.applyReuseFromViewer(item)
                }
            )
        }
    }
}

/// Shell-wired route destination registered in `GoatAppDestinations` for `.mediaStudio(environmentId:)`.
public struct MediaStudioRouteView: View {
    private let environmentId: String
    private let workspace: WorkspaceViewModel

    public init(environmentId: String, workspace: WorkspaceViewModel) {
        self.environmentId = environmentId
        self.workspace = workspace
    }

    public var body: some View {
        let providerAccountsAction: (() -> Void)? = {
            guard workspace.navigator.canOpen(.settingsProviderAccounts),
                  let route = GoatRoute.settingsPageRoute(.settingsProviderAccounts)
            else {
                return nil
            }
            return { [weak workspace] in
                workspace?.navigator.openSettings(route)
            }
        }()

        MediaStudioScreen(
            viewModel: MediaStudioSessionCache.shared.viewModel(
                for: environmentId,
                client: GoatCoreMediaStudioClient(core: workspace.client)
            ),
            onOpenProviderAccounts: providerAccountsAction
        )
        .id(environmentId)
    }
}
