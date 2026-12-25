import SwiftUI

/// The body of the selected Library segment (RN `LibraryTabScreen.tsx:451-701`).
struct LibrarySegmentContent: View {
    @Environment(\.goatPalette) private var palette
    let segment: LibrarySegment
    let machine: MachineSummary?
    let model: LibraryTabModel
    let libraryClient: any GoatLibraryClientProtocol
    let artifactsClient: any GoatArtifactsClientProtocol
    let artifactRefreshKey: Int
    let onSelectSegment: (LibrarySegment) -> Void
    /// nil while the route has no registered screen: rows show without a tap target.
    let onOpenProject: ((LibraryProject) -> Void)?
    let onOpenArtifact: ((ArtifactViewerRoute) -> Void)?
    /// nil while Add Environment is unregistered: the pair card shows no button.
    let onAddEnvironment: (() -> Void)?
    /// Opens the Notes screen when registered (`navigator.canOpen(.notes)`).
    var onOpenNotes: (() -> Void)? = nil

    var body: some View {
        switch segment {
        case .memory:
            memory
        case .files:
            scroll { files }
        case .artifacts:
            scroll { artifacts }
        }
    }

    private func scroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) { content() }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.top, 4)
                .padding(.bottom, 96)
        }
        .scrollIndicators(.hidden)
    }

    /// RN `renderPairMachineCard` (`LibraryTabScreen.tsx:298-318`).
    private func pairCard(title: String, body: String) -> some View {
        LibraryMessageCard(title: title, message: body, spacing: 4) {
            if let onAddEnvironment {
                LibraryCapsuleButton(
                    GoatL10n.sourceText("Scan QR code"),
                    accessibilityLabel: GoatL10n.sourceText("Scan pairing QR code"),
                    isPrimary: true,
                    systemImage: "qrcode.viewfinder",
                    isFullWidth: true,
                    action: onAddEnvironment
                )
                .padding(.top, 12)
            }
        }
    }

    // MARK: - Files (`LibraryTabScreen.tsx:547-634`)

    @ViewBuilder
    private var files: some View {
        let all = model.machineProjects(machine)
        let rows = model.filteredProjects(machine)
        let query = model.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        if model.isSwitchingProjects(to: machine) {
            // RN `TransitionRows`: placeholder rows while the machine's projects arrive.
            VStack(spacing: 0) {
                ForEach(0..<3, id: \.self) { _ in
                    LibraryListRow(symbol: "folder.fill", title: GoatL10n.sourceText("Project name"), lines: ["~/Developer/project · 0 threads"])
                }
            }
            .redacted(reason: .placeholder)
            .accessibilityHidden(true)
        } else if !rows.isEmpty {
            VStack(spacing: 0) {
                ForEach(rows) { project in
                    let row = LibraryListRow(
                        symbol: "folder.fill",
                        title: project.title,
                        lines: ["\(project.workspaceRoot) · \(LibraryTabModel.threadCountLabel(project.activeThreadCount))"],
                        showsDisclosure: onOpenProject != nil
                    )
                    if let onOpenProject {
                        Button { onOpenProject(project) } label: { row }
                            .buttonStyle(.plain)
                            .accessibilityLabel(GoatL10n.sourceText("Browse \(project.title)"))
                    } else {
                        row.accessibilityElement(children: .combine)
                    }
                    Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth)
                }
            }
        } else if !all.isEmpty, !query.isEmpty {
            LibraryMessageCard(
                title: GoatL10n.sourceText("No matching folders"),
                message: GoatL10n.sourceText("No workspace folders match “\(query)”."),
                spacing: 4
            )
        } else if let machine, !LibraryTabModel.isConnected(machine) {
            LibraryMessageCard(
                title: GoatL10n.sourceText("Folders not loaded"),
                message: GoatL10n.sourceText("The folders of \(machine.name) appear once it is connected."),
                spacing: 4
            )
        } else if let machine {
            LibraryMessageCard(
                title: GoatL10n.sourceText("No workspace folders yet"),
                message: GoatL10n.sourceText("Projects opened on \(machine.name) will appear here."),
                spacing: 4
            )
        } else {
            pairCard(
                title: GoatL10n.sourceText("Pair a machine to browse files"),
                body: GoatL10n.sourceText("Scan your desktop QR code to inspect workspace folders and files from your phone.")
            )
        }
        if let machine {
            LibraryBotFilesSectionView(
                machine: machine,
                client: libraryClient,
                connected: LibraryTabModel.isConnected(machine),
                searchQuery: model.searchQuery,
                onOpenArtifact: onOpenArtifact
            )
            .id("bot-files:\(machine.id)")

            LibraryArchivedThreadsSectionView(
                machine: machine,
                client: libraryClient,
                connected: LibraryTabModel.isConnected(machine)
            )
            .id("archived-threads:\(machine.id)")
        }
    }

    // MARK: - Memory (`LibraryTabScreen.tsx:451-478,636-698`)

    @ViewBuilder
    private var memory: some View {
        switch model.memoryRoute(machine: machine) {
        case .pairMachine:
            scroll {
                pairCard(
                    title: GoatL10n.sourceText("Memory lives on your machine"),
                    body: GoatL10n.sourceText("Pair a machine to view workspace folders and machine memory.")
                )
            }
        case .browser(let connected, let supported):
            if let machine {
                LibraryMemoryHost(
                    machine: machine,
                    client: libraryClient,
                    connected: connected,
                    supported: supported,
                    searchQuery: model.searchQuery,
                    knownRoot: model.memoryRoot(of: machine),
                    onMemoryRoot: { [model] in model.noteMemoryRoot($0, machineID: machine.id) },
                    onBrowseFiles: { onSelectSegment(.files) },
                    onOpenNotes: onOpenNotes
                )
                .id(machine.id)
            }
        case .denied:
            scroll {
                LibraryMessageCard(
                    title: GoatL10n.sourceText("Memory is managed on \(machine?.name ?? "")"),
                    message: GoatL10n.sourceText("Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.")
                ) {
                    LibraryCapsuleButton(GoatL10n.sourceText("Browse files")) { onSelectSegment(.files) }
                }
                .accessibilityIdentifier("host-memory-unavailable")
                if let machine {
                    LibraryBotNotesFooterView(
                        machineID: machine.id,
                        client: libraryClient,
                        connected: LibraryTabModel.isConnected(machine),
                        onOpenNotes: onOpenNotes
                    )
                    .id("bot-notes:\(machine.id)")
                }
            }
        }
    }

    // MARK: - Artifacts (`LibraryTabScreen.tsx:511-546`)

    @ViewBuilder
    private var artifacts: some View {
        if let machine {
            LibraryArtifactsHost(
                machine: machine,
                client: artifactsClient,
                searchQuery: model.searchQuery,
                refreshKey: artifactRefreshKey,
                onOpenArtifact: onOpenArtifact
            )
            .id(machine.id)
        } else {
            pairCard(
                title: GoatL10n.sourceText("Artifacts live on your machine"),
                body: GoatL10n.sourceText("Pair a machine to read the pages, diagrams and reports your agents saved there.")
            )
        }
    }
}

/// One memory browser per machine (RN `key={environmentId}`, `HostMemoryBrowser.tsx:126-128`).
struct LibraryMemoryHost: View {
    @State private var model: HostMemoryBrowserModel
    let machine: MachineSummary
    let client: any GoatLibraryClientProtocol
    let connected: Bool
    let supported: Bool
    let searchQuery: String
    let knownRoot: String?
    let onMemoryRoot: (String?) -> Void
    let onBrowseFiles: () -> Void
    let onOpenNotes: (() -> Void)?

    init(
        machine: MachineSummary,
        client: any GoatLibraryClientProtocol,
        connected: Bool,
        supported: Bool,
        searchQuery: String,
        knownRoot: String?,
        onMemoryRoot: @escaping (String?) -> Void,
        onBrowseFiles: @escaping () -> Void,
        onOpenNotes: (() -> Void)? = nil
    ) {
        _model = State(initialValue: HostMemoryBrowserModel(client: client, machineID: machine.id, machineLabel: machine.name))
        self.machine = machine
        self.client = client
        self.connected = connected
        self.supported = supported
        self.searchQuery = searchQuery
        self.knownRoot = knownRoot
        self.onMemoryRoot = onMemoryRoot
        self.onBrowseFiles = onBrowseFiles
        self.onOpenNotes = onOpenNotes
    }

    var body: some View {
        HostMemoryBrowserView(
            model: model,
            connected: connected,
            supported: supported,
            searchQuery: searchQuery,
            knownRoot: knownRoot,
            onBrowseFiles: onBrowseFiles
        ) {
            LibraryBotNotesFooterView(
                machineID: machine.id,
                client: client,
                connected: LibraryTabModel.isConnected(machine),
                onOpenNotes: onOpenNotes
            )
        }
        .onChange(of: model.rootPath) { _, root in onMemoryRoot(root) }
    }
}

/// One artifacts list per machine (RN `ScopedArtifacts key={environmentId}`, `ArtifactsBrowser.tsx:233`).
struct LibraryArtifactsHost: View {
    @State private var model: ArtifactsBrowserModel
    let machine: MachineSummary
    let searchQuery: String
    let refreshKey: Int
    let onOpenArtifact: ((ArtifactViewerRoute) -> Void)?

    init(
        machine: MachineSummary,
        client: any GoatArtifactsClientProtocol,
        searchQuery: String,
        refreshKey: Int,
        onOpenArtifact: ((ArtifactViewerRoute) -> Void)?
    ) {
        _model = State(initialValue: ArtifactsBrowserModel(client: client, machineID: machine.id, machineLabel: machine.name))
        self.machine = machine
        self.searchQuery = searchQuery
        self.refreshKey = refreshKey
        self.onOpenArtifact = onOpenArtifact
    }

    var body: some View {
        ArtifactsBrowserView(
            model: model,
            connected: LibraryTabModel.isConnected(machine),
            connecting: LibraryTabModel.isConnecting(machine),
            searchQuery: searchQuery,
            refreshKey: refreshKey,
            onOpenArtifact: onOpenArtifact.map { open in { record in open(route(record, actions: false)) } },
            onOpenActions: onOpenArtifact.map { open in { record in open(route(record, actions: true)) } }
        )
    }

    private func route(_ record: ArtifactRecord, actions: Bool) -> ArtifactViewerRoute {
        ArtifactRecordCache.shared.remember(record, machineID: machine.id)
        return ArtifactViewerRoute(
            machineID: machine.id,
            machineLabel: machine.name,
            artifactID: record.artifactId,
            record: record,
            showActions: actions
        )
    }
}
