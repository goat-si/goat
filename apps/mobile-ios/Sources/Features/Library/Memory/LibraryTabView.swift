import SwiftUI

/// RN `LibraryTabScreen` (`apps/mobile/src/features/workspace/LibraryTabScreen.tsx`): header with the search
/// toggle, inline search, Files | Memory | Artifacts, the path and machine row, then the segment. No pull
/// to refresh (U1-35). The segment lives on the workspace model so it survives tab switches; it starts on
/// Memory and is not written to disk (`:132`).
///
/// Destinations go through `workspace.navigator`: Project Files (`:559-566`), the Artifact screen
/// (`:521-531`) and Add Environment (`openSettings(navigation, "SettingsEnvironmentNew")`). A control whose
/// route has no registered screen is not offered, and nothing else opens in its place.
public struct LibraryTabView: View {
    private struct CapabilityKey: Equatable {
        let machineID: String?
        let connected: Bool
        let accessRevision: Int
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.workspaceTabActive) private var isTabActive
    @Bindable public var workspace: WorkspaceViewModel
    @State private var model: LibraryTabModel
    @State private var artifactRefreshKey = 0
    @State private var memoryAccessRevision = 0
    @State private var lastLoadedCapabilityKey: CapabilityKey?
    @State private var pendingMemoryAccessRefresh = false
    @State private var pendingArtifactRefresh = false
    @State private var latchedDisplayMachine: MachineSummary?
    private let notices = ArtifactNoticeCenter.shared

    public init(
        workspace: WorkspaceViewModel,
        machineStore: any LibraryMachineStore = UserDefaultsLibraryMachineStore()
    ) {
        self.workspace = workspace
        _model = State(initialValue: LibraryTabModel(store: machineStore))
    }

    private var machines: [MachineSummary] { workspace.machines }
    private var activeMachine: MachineSummary? {
        let shared = LibrarySharedSelection(workspace: workspace)
        return model.activeMachine(
            in: machines,
            sharedID: shared.id,
            revision: shared.revision,
            threads: workspace.untrackedThreads,
            preferredMachineID: workspace.activeMachine?.id
        )
    }
    private var libraryClient: any GoatLibraryClientProtocol { GoatLibraryClientResolver.resolve(workspace.client) }
    private var segment: LibrarySegment { workspace.librarySegment }
    private var navigator: GoatNavigator { workspace.navigator }
    private var canAddEnvironment: Bool { navigator.canOpen(.settingsEnvironmentNew) }
    private var isArtifactOpen: Bool { navigator.path.contains { $0.name == .artifactViewer } }

    private var projectAction: ((LibraryProject) -> Void)? {
        guard navigator.canOpen(.projectFiles) else { return nil }
        return { project in openProject(project) }
    }

    private var artifactAction: ((ArtifactViewerRoute) -> Void)? {
        guard navigator.canOpen(.artifactViewer) else { return nil }
        return { route in openArtifact(route) }
    }

    private var addEnvironmentAction: (() -> Void)? {
        guard canAddEnvironment else { return nil }
        return { addEnvironment() }
    }

    /// Nil hides Open Notes: no computer has a Notes service, or no screen draws it.
    static func openNotesAction(workspace: WorkspaceViewModel) -> (() -> Void)? {
        let navigator = workspace.navigator
        guard workspace.client.offersNotes, navigator.canOpen(.notes) else { return nil }
        return { navigator.navigate(.notes) }
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private func segmentLabel(_ segment: LibrarySegment) -> String {
        switch segment {
        case .files: return GoatL10n.string(.filesTitle, locale: effectiveLocale)
        case .memory: return GoatL10n.string(.memoryTitle, locale: effectiveLocale)
        case .artifacts:
            return MobileFeatureL10n.string(.libraryArtifacts, locale: effectiveLocale)
        }
    }

    public var body: some View {
        let machine = activeMachine
        // Latch the machine delivered to child segments while hidden so HostMemoryBrowserView and
        // ArtifactsBrowserView never re-fire background RPCs while Library sits hidden in retained slots.
        let contentMachine = isTabActive ? machine : latchedDisplayMachine
        let currentCapabilityKey = CapabilityKey(
            machineID: machine?.id,
            connected: machine.map(LibraryTabModel.isConnected) ?? false,
            accessRevision: memoryAccessRevision
        )
        VStack(spacing: 0) {
            if model.isSearchOpen {
                WorkspaceSearchHeader(
                    LibraryTabModel.searchPlaceholder(for: segment),
                    accessibilityLabel: LibraryTabModel.searchAccessibilityLabel(for: segment),
                    text: $model.searchQuery,
                    onClose: { withAnimation(.snappy(duration: 0.2)) { model.toggleSearch() } }
                )
            } else {
                WorkspaceTabHeader(
                    accountInitials: workspace.accountInitials,
                    trailingSymbol: "magnifyingglass",
                    trailingAccessibilityLabel: GoatL10n.sourceText("Filter library"),
                    onAccountTap: { workspace.presentAccountMenu() },
                    onTrailingTap: { withAnimation(.snappy(duration: 0.2)) { model.toggleSearch() } }
                ) {
                    Text(GoatL10n.string(.libraryTitle, locale: effectiveLocale))
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                }
            }
            segmentedControl
            pathRow(machine: machine)
            if let current = machine,
               !LibraryTabModel.isConnected(current),
               let fallback = model.onlineFallbackMachine(
                   in: machines,
                   current: current,
                   threads: workspace.untrackedThreads
               ),
               fallback.id != current.id {
                onlineFallbackBanner(offline: current, online: fallback)
            }
            LibrarySegmentContent(
                segment: segment,
                machine: contentMachine,
                model: model,
                libraryClient: libraryClient,
                artifactsClient: GoatLibraryClientResolver.resolveArtifacts(workspace.client),
                artifactRefreshKey: artifactRefreshKey,
                onSelectSegment: select,
                onOpenProject: projectAction,
                onOpenArtifact: artifactAction,
                onAddEnvironment: addEnvironmentAction,
                onOpenNotes: Self.openNotesAction(workspace: workspace)
            )
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea())
        .overlay(alignment: .bottom) { noticeToast }
        .onAppear {
            if isTabActive {
                latchedDisplayMachine = machine
            }
            let model = model
            let owner = workspace
            owner.libraryMachinePick = { [weak owner] id in
                guard let owner else { return }
                let shared = LibrarySharedSelection(workspace: owner)
                model.chooseMachine(id, sharedID: shared.id, revision: shared.revision)
            }
            owner.librarySelectedMachineID = { [weak owner] in
                guard let owner else { return nil }
                let shared = LibrarySharedSelection(workspace: owner)
                return model.activeMachine(
                    in: owner.machines,
                    sharedID: shared.id,
                    revision: shared.revision,
                    threads: owner.untrackedThreads,
                    preferredMachineID: owner.activeMachine?.id
                )?.id
            }
        }
        .onChange(of: isTabActive, initial: true) { _, active in
            guard active else { return }
            latchedDisplayMachine = activeMachine
            if pendingMemoryAccessRefresh {
                pendingMemoryAccessRefresh = false
                memoryAccessRevision &+= 1
            }
            if pendingArtifactRefresh {
                pendingArtifactRefresh = false
                artifactRefreshKey += 1
            }
        }
        .onChange(of: machine) { _, next in
            if isTabActive {
                latchedDisplayMachine = next
            }
        }
        .onChange(of: isArtifactOpen) { wasOpen, isOpen in
            // RN reloads the list when Library regains focus (`LibraryTabScreen.tsx:136-137`).
            if wasOpen, !isOpen {
                if isTabActive {
                    artifactRefreshKey += 1
                } else {
                    pendingArtifactRefresh = true
                }
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .goatLiveMemoryAccessDidChange)) { event in
            guard let id = event.object as? String, id == machine?.id else { return }
            if isTabActive {
                memoryAccessRevision &+= 1
            } else {
                pendingMemoryAccessRefresh = true
            }
        }
        .task(id: isTabActive ? currentCapabilityKey : nil) {
            guard isTabActive, let machine, currentCapabilityKey != lastLoadedCapabilityKey else { return }
            await model.loadCapabilities(machineID: machine.id, connected: LibraryTabModel.isConnected(machine), client: libraryClient)
            guard !Task.isCancelled else { return }
            await model.loadProjects(machineID: machine.id, client: libraryClient)
            guard !Task.isCancelled else { return }
            lastLoadedCapabilityKey = currentCapabilityKey
        }
        .task(id: notices.message) {
            guard notices.message != nil else { return }
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled { notices.message = nil }
        }
    }

    private func select(_ segment: LibrarySegment) {
        withAnimation(.snappy(duration: 0.18)) { workspace.librarySegment = segment }
    }

    /// RN segmented control (`LibraryTabScreen.tsx:376-416`): white track on white canvas with a soft tonal active pill.
    private var segmentedControl: some View {
        let isDark = RNWorkspaceSurfaces.isDark(palette)
        let activeFill = isDark ? palette.groupedCard.color : GoatHexColor(hex: 0xEFF1F5).color
        return HStack(spacing: 4) {
            ForEach(LibrarySegment.allCases) { item in
                let isActive = segment == item
                let label = segmentLabel(item)
                Button { select(item) } label: {
                    Text(label)
                        .font(.subheadline.weight(isActive ? .semibold : .medium))
                        .foregroundStyle(isActive ? palette.foreground.color : palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, minHeight: 36)
                        .background(isActive ? activeFill : Color.clear)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(label)
                .accessibilityAddTraits(isActive ? [.isSelected, .isButton] : .isButton)
            }
        }
        .padding(4)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 12)
    }

    /// RN path and machine row (`LibraryTabScreen.tsx:418-449`).
    private func pathRow(machine: MachineSummary?) -> some View {
        let chip = LibraryTabModel.machineChip(machineCount: machines.count, chosenLabel: machine?.name)
        return HStack(spacing: 8) {
            Image(systemName: "folder")
                .font(.system(size: 15))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(model.pathLabel(segment: segment, machine: machine, locale: effectiveLocale))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            switch chip {
            case .label(let label):
                RNCompactChip(label: label, isGlass: true)
                    .accessibilityIdentifier("library-machine-pill")
            case .opensMachines(let label):
                Button { workspace.isMachinePickerPresented = true } label: {
                    RNCompactChip(label: label, trailingSymbol: "chevron.down", isGlass: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Library machine, \(label). Double tap to change."))
                .accessibilityIdentifier("library-machine-pill")
            case .addEnvironment:
                if canAddEnvironment {
                    let pairLabel = GoatL10n.string(.actionPairMachine, locale: effectiveLocale)
                    Button { addEnvironment() } label: {
                        RNCompactChip(label: pairLabel, trailingSymbol: "chevron.down", isGlass: true)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(pairLabel)
                    .accessibilityIdentifier("library-machine-pill")
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 10)
    }

    @ViewBuilder
    private func onlineFallbackBanner(offline: MachineSummary, online: MachineSummary) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "wifi.exclamationmark")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(GoatL10n.sourceText("\(offline.name) is offline"))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            Button {
                let shared = LibrarySharedSelection(workspace: workspace)
                model.chooseMachine(online.id, sharedID: shared.id, revision: shared.revision)
            } label: {
                Text(GoatL10n.sourceText("Switch to \(online.name)"))
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .overlay(
                        Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Switch to online machine \(online.name)"))
            .accessibilityIdentifier("library-online-fallback-button")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .librarySurface(palette, radius: 14)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 10)
    }

    @ViewBuilder
    private var noticeToast: some View {
        if let message = notices.message {
            Button { notices.message = nil } label: {
                Text(message)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .workspaceFloatingGlass(palette, in: RoundedRectangle(cornerRadius: 16, style: .continuous), interactive: true, elevated: true)
            }
            .buttonStyle(.plain)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 96)
            .transition(.opacity)
            .accessibilityAddTraits(.isStaticText)
        }
    }

    // MARK: - Destinations

    private func openProject(_ project: LibraryProject) {
        navigator.navigate(LibraryTabModel.projectFilesRoute(project))
    }

    private func openArtifact(_ route: ArtifactViewerRoute) {
        navigator.navigate(ArtifactViewerDestination.route(for: route))
    }

    private func addEnvironment() {
        if let page = GoatRoute.settingsPageRoute(.settingsEnvironmentNew) {
            navigator.openSettings(page)
        }
    }
}
