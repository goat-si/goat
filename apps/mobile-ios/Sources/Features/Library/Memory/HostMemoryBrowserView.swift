import SwiftUI

/// RN `HostMemoryBrowser` (`features/library/HostMemoryBrowser.tsx:270-686`): connect card, unavailable card,
/// loading, error, the read-only reader and the folder / file list. It owns its scroll view, like RN.
public struct HostMemoryBrowserView<Footer: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: HostMemoryBrowserModel
    let connected: Bool
    let supported: Bool
    let searchQuery: String
    /// The memory folder this computer reported before, for a screen that opens while it is away.
    let knownRoot: String?
    let onBrowseFiles: () -> Void
    private let footer: () -> Footer

    public init(
        model: HostMemoryBrowserModel,
        connected: Bool,
        supported: Bool,
        searchQuery: String,
        knownRoot: String? = nil,
        onBrowseFiles: @escaping () -> Void,
        @ViewBuilder footer: @escaping () -> Footer
    ) {
        self.model = model
        self.connected = connected
        self.supported = supported
        self.searchQuery = searchQuery
        self.knownRoot = knownRoot
        self.onBrowseFiles = onBrowseFiles
        self.footer = footer
    }

    private struct ConnectionKey: Equatable {
        let connected: Bool
        let supported: Bool
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        content
            .task(id: ConnectionKey(connected: connected, supported: supported)) {
                await model.connectionChanged(connected: connected, supported: supported)
            }
    }

    @ViewBuilder
    private var content: some View {
        if !connected {
            scroll {
                LibraryMessageCard(
                    title: GoatL10n.sourceText("Connect to \(model.machineLabel) to browse memory"),
                    message: HostMemoryCopy.offline(root: model.rootPath ?? knownRoot),
                    spacing: 8
                )
            }
        } else if !supported || isUnavailable {
            scroll { unavailableCard }
        } else if case .loading = model.listState {
            scroll { LibraryLoadingCard(label: GoatL10n.sourceText("Loading host memory...")) }
        } else if case .error(let message) = model.listState {
            scroll { errorCard(message) }
        } else if model.reader != .idle {
            HostMemoryReaderView(model: model)
        } else {
            listView
        }
    }

    private var isUnavailable: Bool {
        if case .ready(let available, _, _) = model.listState { return !available }
        return false
    }

    private func scroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                content()
                footer()
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 4)
            .padding(.bottom, 96)
        }
        .scrollIndicators(.hidden)
    }

    /// RN `host-memory-unavailable` (`HostMemoryBrowser.tsx:290-335`): Retry only when the host did not
    /// switch memory off.
    private var unavailableCard: some View {
        LibraryMessageCard(
            title: GoatL10n.sourceText("Memory is managed on \(model.machineLabel)"),
            message: GoatL10n.sourceText("Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.")
        ) {
            HStack(spacing: 8) {
                LibraryCapsuleButton(GoatL10n.sourceText("Browse files"), action: onBrowseFiles)
                if supported {
                    LibraryCapsuleButton(
                        GoatL10n.string(.actionRetry, locale: effectiveLocale),
                        accessibilityLabel: GoatL10n.sourceText("Retry loading memory")
                    ) {
                        Task { await model.load() }
                    }
                }
            }
        }
        .accessibilityIdentifier("host-memory-unavailable")
    }

    private func errorCard(_ message: String) -> some View {
        LibraryMessageCard(title: GoatL10n.sourceText("Could not load memory"), message: message) {
            HStack(spacing: 8) {
                LibraryCapsuleButton(
                    GoatL10n.string(.actionRetry, locale: effectiveLocale),
                    accessibilityLabel: GoatL10n.sourceText("Retry loading memory"),
                    isPrimary: true
                ) {
                    Task { await model.load() }
                }
                LibraryCapsuleButton(GoatL10n.sourceText("Browse files"), action: onBrowseFiles)
            }
        }
    }

    // MARK: - List

    private var listView: some View {
        VStack(spacing: 0) {
            if model.canGoBackToFolderList(searchQuery: searchQuery), let folder = model.activeFolder {
                LibraryPinnedBackHeader(
                    label: GoatL10n.sourceText("All memory · \(folder)"),
                    accessibilityLabel: GoatL10n.sourceText("Back to all memory folders"),
                    action: { model.activeFolder = nil }
                )
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    statusBar
                    let rows = model.rows(searchQuery: searchQuery)
                    if !rows.isEmpty {
                        VStack(spacing: 0) {
                            ForEach(rows) { row in rowView(row) }
                        }
                    } else if !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        LibraryMessageCard(
                            title: GoatL10n.sourceText("No matching memory files"),
                            message: GoatL10n.sourceText("No memory entries match \"\(searchQuery.trimmingCharacters(in: .whitespacesAndNewlines))\"."),
                            spacing: 4
                        )
                    } else {
                        emptyCard
                    }
                    footer()
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.top, model.canGoBackToFolderList(searchQuery: searchQuery) ? 12 : 4)
                .padding(.bottom, 96)
            }
            .scrollIndicators(.hidden)
        }
    }

    /// RN status bar (`HostMemoryBrowser.tsx:547-575`): count, "Sync on", conflicts, refresh.
    private var statusBar: some View {
        let (status, files): (HostMemoryStatusSnapshot?, [HostMemoryFileEntry]) = {
            if case .ready(_, let status, let files) = model.listState { return (status, files) }
            return (nil, [])
        }()
        let total = status?.fileCount ?? files.count
        let conflicts = status?.conflictCount ?? 0
        return HStack(spacing: 8) {
            HStack(spacing: 8) {
                Text(HostMemoryBrowserModel.fileCountLabel(total))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .monospacedDigit()
                if status?.syncEnabled == true {
                    Text(GoatL10n.sourceText("Sync on"))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                if conflicts > 0 {
                    Text(HostMemoryBrowserModel.conflictLabel(conflicts))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.warning.color)
                }
            }
            Spacer(minLength: 8)
            Button {
                Task { await model.load() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.string(.memoryRefresh, locale: effectiveLocale))
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    @ViewBuilder
    private func rowView(_ row: HostMemoryRow) -> some View {
        switch row {
        case .folder(let name, let fileCount, _):
            Button {
                model.activeFolder = name
            } label: {
                LibraryListRow(
                    symbol: "folder.fill",
                    title: name,
                    lines: [HostMemoryBrowserModel.folderFileCountLabel(fileCount)]
                )
            }
            .buttonStyle(.plain)
            .accessibilityLabel(name)
        case .file(let entry, let displayName, let secondaryLabel):
            let size = HostMemoryListing.formatBytes(entry.bytes) + (entry.hasConflict ? " · " + GoatL10n.sourceText("Conflict") : "")
            Button {
                Task { await model.openFile(path: entry.path, title: secondaryLabel == nil ? nil : displayName) }
            } label: {
                LibraryListRow(
                    symbol: "doc.text",
                    title: displayName,
                    lines: [secondaryLabel, size].compactMap { $0 }
                )
            }
            .buttonStyle(.plain)
            .accessibilityLabel(secondaryLabel == nil ? entry.path : "\(displayName), \(entry.path)")
        }
    }

    private var emptyCard: some View {
        LibraryMessageCard(
            title: GoatL10n.sourceText("No memory files yet"),
            message: HostMemoryCopy.empty(machine: model.machineLabel, root: model.rootPath ?? knownRoot)
        ) {
            HStack(spacing: 8) {
                LibraryCapsuleButton(
                    GoatL10n.string(.actionRefresh, locale: effectiveLocale),
                    accessibilityLabel: GoatL10n.string(.memoryRefresh, locale: effectiveLocale)
                ) {
                    Task { await model.load() }
                }
                LibraryCapsuleButton(GoatL10n.sourceText("Browse files"), action: onBrowseFiles)
            }
        }
        .accessibilityIdentifier("host-memory-empty")
    }
}

public extension HostMemoryBrowserView where Footer == EmptyView {
    init(
        model: HostMemoryBrowserModel,
        connected: Bool,
        supported: Bool,
        searchQuery: String,
        onBrowseFiles: @escaping () -> Void
    ) {
        self.init(
            model: model,
            connected: connected,
            supported: supported,
            searchQuery: searchQuery,
            onBrowseFiles: onBrowseFiles,
            footer: { EmptyView() }
        )
    }
}
