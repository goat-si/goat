import SwiftUI

/// RN `LibraryTabScreen` (`apps/mobile/src/features/workspace/LibraryTabScreen.tsx`) 1:1:
/// - `WorkspaceTabHeader` (account avatar → account menu | `"Library"` | `magnifyingglass`/`xmark` search toggle)
/// - Inline `WorkspaceSearchField` while search is open
/// - RN 3-way segmented control (`Files | Memory | Artifacts`, `cornerRadius: 12`, active `card` `cornerRadius: 8`)
/// - RN path & machine pill row (`folder` + path label + glass machine chip that opens the machine switcher)
/// - Files: the workspace root (tap opens the files browser) · Memory: RN live managed-on-machine card · Artifacts: saved artifacts.
/// Settings, paired hosts, Pull requests and Pair a machine live in the account menu, never here.
public struct LibraryTabView: View {
    private struct FilesBrowserSheet: Identifiable {
        let id = UUID()
        let viewModel: FilesBrowserViewModel
    }

    @Environment(\.goatPalette) private var palette
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel: LibraryViewModel
    @State private var filesBrowser: FilesBrowserSheet?
    public let onOpenSection: ((LibrarySectionSummary) -> Void)?

    public init(
        workspace: WorkspaceViewModel,
        onOpenSection: ((LibrarySectionSummary) -> Void)? = nil
    ) {
        self.workspace = workspace
        self.onOpenSection = onOpenSection
        let model = LibraryViewModel()
        model.selectedSegment = workspace.librarySegment
        _viewModel = State(initialValue: model)
    }

    public var body: some View {
        let machines = workspace.snapshot?.machines ?? []
        let activeMachine = viewModel.resolvedMachine(from: workspace.snapshot)

        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: viewModel.isSearchPresented ? "xmark" : "magnifyingglass",
                trailingAccessibilityLabel: viewModel.isSearchPresented ? "Close library search" : "Filter library",
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: {
                    withAnimation(.snappy(duration: 0.2)) {
                        viewModel.toggleSearch()
                    }
                }
            ) {
                Text("Library")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
            }

            if viewModel.isSearchPresented {
                WorkspaceSearchField(searchPlaceholder, text: $viewModel.searchQuery)
            }

            librarySegmentedControl

            pathAndMachineRow(activeMachine: activeMachine, machines: machines)

            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    switch viewModel.selectedSegment {
                    case .files:
                        filesSegmentContent(activeMachine: activeMachine, machines: machines)
                    case .memory:
                        memorySegmentContent(activeMachine: activeMachine, machines: machines)
                    case .artifacts:
                        artifactsSegmentContent(activeMachine: activeMachine, machines: machines)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.top, 4)
                .padding(.bottom, 16)
            }
            .scrollIndicators(.hidden)
            .refreshable {
                await workspace.refresh()
                await viewModel.loadFilesRoot(using: workspace.client, threadID: nil)
            }
        }
        .background(palette.screen.color)
        .sheet(item: $filesBrowser) { sheet in
            FilesBrowserView(viewModel: sheet.viewModel)
                .environment(\.goatPalette, palette)
        }
        .task(id: workspace.snapshot?.activeMachine?.id) {
            guard !machines.isEmpty else { return }
            await viewModel.loadFilesRoot(using: workspace.client, threadID: nil)
        }
    }

    private var searchPlaceholder: String {
        switch viewModel.selectedSegment {
        case .files:
            return "Filter files by name"
        case .memory:
            return "Filter memory files"
        case .artifacts:
            return "Filter artifacts by title"
        }
    }

    /// RN `Files | Memory | Artifacts` segmented control (`LibraryTabScreen.tsx` tablist).
    private var librarySegmentedControl: some View {
        HStack(spacing: 4) {
            ForEach(LibrarySegment.allCases) { segment in
                let isActive = viewModel.selectedSegment == segment
                Button {
                    withAnimation(.snappy(duration: 0.18)) {
                        viewModel.selectedSegment = segment
                        workspace.librarySegment = segment
                    }
                } label: {
                    Text(segment.rawValue)
                        .font(.system(size: 14, weight: isActive ? .semibold : .medium))
                        .foregroundStyle(isActive ? palette.foreground.color : palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, minHeight: 36)
                        .background(isActive ? palette.card.color : Color.clear)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isActive ? .isSelected : [])
            }
        }
        .padding(4)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 2)
        .padding(.bottom, 10)
    }

    /// RN path & machine pill row: one machine shows a plain glass chip, several open the machine switcher,
    /// none offers pairing.
    private func pathAndMachineRow(activeMachine: MachineSummary?, machines: [MachineSummary]) -> some View {
        let machineLabel = activeMachine?.name ?? "Pair machine"
        return HStack(spacing: 8) {
            Image(systemName: "folder")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)

            Text(viewModel.pathLabel(for: workspace.snapshot))
                .font(.system(size: 13, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)

            Spacer(minLength: 8)

            if machines.count == 1, activeMachine != nil {
                RNCompactChip(label: machineLabel, isGlass: true)
                    .accessibilityLabel("Library machine, \(machineLabel)")
            } else {
                Button {
                    if machines.isEmpty {
                        workspace.presentPairing()
                    } else {
                        workspace.isMachinePickerPresented = true
                    }
                } label: {
                    RNCompactChip(label: machineLabel, trailingSymbol: "chevron.down", isGlass: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(
                    machines.isEmpty ? "Pair machine" : "Library machine, \(machineLabel). Double tap to change."
                )
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 6)
    }

    // MARK: - Files

    @ViewBuilder
    private func filesSegmentContent(activeMachine: MachineSummary?, machines: [MachineSummary]) -> some View {
        if machines.isEmpty {
            pairMachineCard(
                title: "Pair a machine to browse files",
                body: "Pair your desktop to inspect workspace folders and files from your phone."
            )
        } else {
            switch viewModel.filesRootState {
            case .idle, .loading:
                RNInsetListSection {
                    HStack(spacing: 10) {
                        ProgressView().tint(palette.primary.color)
                        Text("Loading workspace files…")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Spacer()
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 14)
                }
            case .failed(let message):
                messageCard(title: "Files unavailable", body: message) {
                    GoatCardActionButton("Retry", systemImage: "arrow.clockwise") {
                        Task { await viewModel.loadFilesRoot(using: workspace.client, threadID: nil) }
                    }
                }
            case .loaded(let entries):
                let rows = viewModel.filteredFileRows()
                if rows.isEmpty {
                    if entries.isEmpty {
                        messageCard(
                            title: "No workspace folders yet",
                            body: "Projects opened on \(activeMachine?.name ?? "this machine") will appear here."
                        )
                    } else {
                        messageCard(
                            title: "No matching folders",
                            body: "No workspace files match “\(viewModel.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines))”."
                        )
                    }
                } else {
                    RNInsetListSection {
                        ForEach(Array(rows.enumerated()), id: \.element.id) { index, entry in
                            Button {
                                openFilesBrowser(at: entry)
                            } label: {
                                insetRowContent(
                                    sfSymbol: LibraryViewModel.fileRowSymbol(for: entry),
                                    title: entry.name,
                                    subtitle: fileSubtitle(for: entry),
                                    trailingText: nil,
                                    showsDisclosure: true
                                )
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Browse \(entry.name)")
                            if index < rows.count - 1 {
                                insetDivider(leadingInset: 50)
                            }
                        }
                    }
                }
            }
        }
    }

    private func fileSubtitle(for entry: FileTreeEntryItem) -> String? {
        guard entry.kind != .directory, let bytes = entry.sizeBytes else { return nil }
        return ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }

    private func openFilesBrowser(at entry: FileTreeEntryItem) {
        let browser = FilesBrowserViewModel(threadID: nil, client: workspace.client)
        if entry.kind == .directory {
            browser.currentDirectoryPath = entry.path
        } else {
            Task { await browser.openFilePreview(path: entry.path) }
        }
        filesBrowser = FilesBrowserSheet(viewModel: browser)
    }

    // MARK: - Memory

    /// RN live Memory segment when the host's memory cannot be browsed from the phone
    /// (LibraryTabScreen.tsx "host-memory-unavailable" card): the native app has no memory client yet.
    @ViewBuilder
    private func memorySegmentContent(activeMachine: MachineSummary?, machines: [MachineSummary]) -> some View {
        if machines.isEmpty {
            pairMachineCard(
                title: "Memory lives on your machine",
                body: "Pair a machine to view workspace folders and machine memory."
            )
        } else {
            let machineLabel = activeMachine?.name ?? "this machine"
            messageCard(
                title: "Memory is managed on \(machineLabel)",
                body: "Browsing memory from this app is not available yet. Switch to Files to inspect workspace folders."
            ) {
                GoatCardActionButton("Browse files", systemImage: "folder") {
                    withAnimation(.snappy(duration: 0.18)) {
                        viewModel.selectedSegment = .files
                        workspace.librarySegment = .files
                    }
                }
            }
        }
    }

    // MARK: - Artifacts

    @ViewBuilder
    private func artifactsSegmentContent(activeMachine: MachineSummary?, machines: [MachineSummary]) -> some View {
        let sections = viewModel.artifactSections(from: workspace.snapshot?.librarySections ?? [])
        if machines.isEmpty {
            pairMachineCard(
                title: "Artifacts live on your machine",
                body: "Pair a machine to read the pages, diagrams and reports your agents saved there."
            )
        } else if sections.isEmpty {
            messageCard(
                title: "No artifacts yet",
                body: "Pages, diagrams and reports your agents save on \(activeMachine?.name ?? "this machine") will appear here."
            )
        } else {
            RNInsetListSection {
                ForEach(Array(sections.enumerated()), id: \.element.id) { index, section in
                    libraryRow(section)
                    if index < sections.count - 1 {
                        insetDivider(leadingInset: 50)
                    }
                }
            }
        }
    }

    // MARK: - Shared rows and cards

    private func pairMachineCard(title: String, body: String) -> some View {
        messageCard(title: title, body: body) {
            GoatPrimaryButton("Pair machine", systemImage: "qrcode.viewfinder", isFullWidth: true) {
                workspace.presentPairing()
            }
        }
    }

    private func messageCard(title: String, body: String) -> some View {
        messageCard(title: title, body: body) { EmptyView() }
    }

    private func messageCard<Action: View>(
        title: String,
        body: String,
        @ViewBuilder action: () -> Action
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
            Text(body)
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
            action()
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .rnInboxCardStyle(palette, radius: 20)
    }

    @ViewBuilder
    private func libraryRow(_ section: LibrarySectionSummary) -> some View {
        if LibrarySectionDestination.resolve(sectionID: section.id) == nil, let onOpenSection {
            Button {
                onOpenSection(section)
            } label: {
                insetRowContent(
                    sfSymbol: section.sfSymbol,
                    title: section.title,
                    subtitle: section.subtitle,
                    trailingText: "\(section.itemCount)",
                    showsDisclosure: true
                )
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(section.title), \(section.itemCount) items")
            .accessibilityHint(section.subtitle)
        } else {
            insetRowContent(
                sfSymbol: section.sfSymbol,
                title: section.title,
                subtitle: section.subtitle,
                trailingText: "\(section.itemCount)",
                showsDisclosure: false
            )
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(section.title), \(section.subtitle), \(section.itemCount) items")
        }
    }

    /// RN flat row inside an inset-grouped `ListSection` (`20pt` leading monochrome icon, `16pt` medium title,
    /// trailing count + chevron only when the row opens something).
    private func insetRowContent(
        sfSymbol: String,
        title: String,
        subtitle: String?,
        trailingText: String?,
        showsDisclosure: Bool
    ) -> some View {
        let muted = !showsDisclosure
        return HStack(spacing: 14) {
            Image(systemName: sfSymbol)
                .font(.system(size: 18, weight: .regular))
                .foregroundStyle(muted ? palette.iconMuted.color : palette.icon.color)
                .frame(width: 22, height: 22)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(muted ? palette.foregroundMuted.color : palette.foreground.color)
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }

            Spacer(minLength: 8)

            if let trailingText {
                Text(trailingText)
                    .font(.system(size: 13, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }

            if showsDisclosure {
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .frame(minHeight: 54, alignment: .leading)
        .contentShape(Rectangle())
    }

    private func insetDivider(leadingInset: CGFloat) -> some View {
        Rectangle()
            .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
            .frame(height: 1)
            .padding(.leading, leadingInset)
    }
}
