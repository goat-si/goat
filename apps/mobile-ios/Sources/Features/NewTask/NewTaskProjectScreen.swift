import SwiftUI

/// Project picker for starting or retargeting a new thread (RN `NewTaskRouteScreen`).
public struct NewTaskProjectScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable private var flow: NewTaskFlowStore
    private let defaultMachine: Bool
    private let onBack: () -> Void
    private let onOpenDraft: (GoatRoute) -> Void
    private let onAddProject: (() -> Void)?
    /// The draft this picker was pushed from; nil when the shell opened it (then a pick opens a new draft).
    private let retargetDraftId: String??

    @State private var searchText = ""
    @State private var isShowingFolderPrompt = false
    @State private var folderPathInput = ""
    @State private var isStartingLocation = false
    /// The fleet machine this picker was opened for (`NewTaskFlowStore.takeProjectPickerMachine()`).
    @State private var machineScope: String?
    @State private var tookMachineScope = false
    @FocusState private var isSearchFocused: Bool

    public init(
        flow: NewTaskFlowStore,
        defaultMachine: Bool = false,
        onBack: @escaping () -> Void,
        onOpenDraft: @escaping (GoatRoute) -> Void,
        onAddProject: (() -> Void)? = nil,
        retargetDraftId: String?? = .none
    ) {
        self.retargetDraftId = retargetDraftId
        self.flow = flow
        self.defaultMachine = defaultMachine
        self.onBack = onBack
        self.onOpenDraft = onOpenDraft
        self.onAddProject = onAddProject
    }

    private var pickerState: NewTaskProjectPickerState {
        NewTaskProjectPickerModel.buildState(
            context: flow.context,
            isLoadingContext: flow.isLoadingContext,
            contextLoadError: flow.contextLoadError,
            activeEnvironmentId: flow.activeRecord?.environmentId,
            defaultMachine: defaultMachine,
            searchText: searchText,
            hasAddProjectHandler: onAddProject != nil,
            machineScope: machineScope
        )
    }

    private var flowAlertPresented: Binding<Bool> {
        flowAlertBinding
    }

    /// RN button titles (`usePromptLinkResolver.ts:329-333`).
    static func title(of action: NewTaskFlowAlert.Action) -> String {
        switch action {
        case .cancel: return "Cancel"
        case .useWithoutProject: return "Use without project"
        case .clone: return "Clone"
        }
    }

    private var flowAlertBinding: Binding<Bool> {
        Binding(
            get: { flow.alert != nil },
            set: { presented in
                if !presented { flow.alert = nil }
            }
        )
    }

    public var body: some View {
        let state = pickerState
        ScrollView {
            VStack(spacing: GoatTokens.Layout.sectionSpacing) {
                if state.showsSearchField {
                    searchField
                }

                if let startTarget = state.startTarget {
                    startLocationsCard(machine: startTarget)
                }

                if state.allRows.isEmpty, let emptyState = state.emptyState {
                    emptyCard(emptyState, showsAddProject: state.showsAddProject)
                } else if state.visibleRows.isEmpty, let emptyState = state.emptyState {
                    noSearchMatchView(emptyState)
                } else if !state.visibleRows.isEmpty {
                    projectsCard(rows: state.visibleRows)
                }

                if state.showsAddProject && !state.allRows.isEmpty {
                    addProjectRowCard
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 8)
            .padding(.bottom, 24)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .scrollDismissesKeyboard(.interactively)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle("Choose project")
        .toolbar {
            if state.showsAddProject, let onAddProject {
                ToolbarItem(placement: .primaryAction) {
                    Button(action: onAddProject) {
                        Image(systemName: "plus")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel("Add project")
                }
            }
        }
        .onAppear {
            guard !tookMachineScope else { return }
            tookMachineScope = true
            machineScope = flow.takeProjectPickerMachine()
        }
        .task {
            await flow.reloadIfNeeded()
        }
        .alert("Folder path", isPresented: $isShowingFolderPrompt) {
            TextField("~/project", text: $folderPathInput)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .autocorrectionDisabled()
            Button("Start here") {
                guard let target = state.startTarget else { return }
                let entered = folderPathInput
                Task { await startInFolder(path: entered, environmentId: target.id) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            if let machine = state.startTarget?.label {
                Text("Enter a folder on \(machine). The thread starts there.")
            }
        }
        .alert(flow.alert?.title ?? "", isPresented: flowAlertPresented) {
            if let actions = flow.alert?.actions, !actions.isEmpty {
                // RN usePromptLinkResolver.ts missing-repository dialog.
                ForEach(actions, id: \.self) { action in
                    Button(Self.title(of: action), role: action == .cancel ? .cancel : nil) {
                        flow.answerMissingRepository(action)
                    }
                }
            } else {
                Button("OK", role: .cancel) { flow.alert = nil }
            }
        } message: {
            if let message = flow.alert?.message {
                Text(message)
            }
        }
    }

    // MARK: - Search Field

    private var searchField: some View {
        let style = GoatChromeStyleResolver.searchField(palette: palette, isEnabled: true)
        let showsClear = !searchText.isEmpty
        return HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(style.icon.color)
                .accessibilityHidden(true)

            TextField(
                "Search projects",
                text: $searchText,
                prompt: Text("Search projects")
                    .foregroundStyle(style.placeholder.color)
            )
            .font(GoatTokens.Typography.body)
            .foregroundStyle(style.text.color)
            .textFieldStyle(.plain)
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .autocorrectionDisabled()
            .tint(palette.focus.color)
            .focused($isSearchFocused)
            .accessibilityLabel("Search projects")
            .frame(maxWidth: .infinity, minHeight: GoatChromeMetrics.minimumTouchTarget, alignment: .leading)

            if showsClear {
                Button {
                    searchText = ""
                    isSearchFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(style.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel("Clear project search")
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, showsClear ? 2 : 12)
        .frame(minHeight: GoatChromeMetrics.minimumTouchTarget)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(style.background.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(style.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .onTapGesture {
            isSearchFocused = true
        }
    }

    // MARK: - Start Locations

    private func startLocationsCard(machine: NewTaskEnvironmentOption) -> some View {
        VStack(spacing: 0) {
            startLocationRow(
                title: "No project",
                subtitle: "Start in the default folder on \(machine.label)",
                symbol: "text.bubble"
            ) {
                Task { await startWithoutProject(environmentId: machine.id) }
            }

            rowDivider

            startLocationRow(
                title: "Folder path",
                subtitle: "Start in any folder on \(machine.label)",
                symbol: "folder"
            ) {
                folderPathInput = ""
                isShowingFolderPrompt = true
            }
        }
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }

    private func startLocationRow(
        title: String,
        subtitle: String,
        symbol: String,
        action: @escaping () -> Void
    ) -> some View {
        Button {
            haptics?.selectionTick()
            action()
        } label: {
            HStack(spacing: 12) {
                Image(systemName: symbol)
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 28, height: 28)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(subtitle)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isStartingLocation)
        .accessibilityLabel(title)
    }

    // MARK: - Project Rows

    private func projectsCard(rows: [NewTaskProjectPickerRow]) -> some View {
        VStack(spacing: 0) {
            ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                if index > 0 {
                    rowDivider
                }
                projectRow(row)
            }
        }
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }

    private func projectRow(_ row: NewTaskProjectPickerRow) -> some View {
        Button {
            haptics?.selectionTick()
            if let route = flow.chooseProject(
                environmentId: row.selectionTarget.environmentId,
                projectId: row.selectionTarget.id,
                retargeting: retargetDraftId ?? flow.activeDraftId
            ) {
                onOpenDraft(route)
            } else {
                onBack()
            }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: row.isPinned ? "pin.fill" : "folder")
                    .font(.system(size: 17, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 28, height: 28)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(row.title)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(row.subtitle)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel(row.title)
    }

    private var addProjectRowCard: some View {
        Button {
            haptics?.selectionTick()
            onAddProject?()
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "plus")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 28, height: 28)
                    .accessibilityHidden(true)

                Text("Add new project")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)

                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
        .accessibilityLabel("Add new project")
    }

    // MARK: - Empty & Loading States

    private func emptyCard(_ state: NewTaskProjectEmptyState, showsAddProject: Bool) -> some View {
        VStack(spacing: 12) {
            if state.isLoading {
                ProgressView()
                    .tint(palette.iconMuted.color)
            }
            Text(state.title)
                .font(.system(size: 18, weight: .bold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(state.detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            if showsAddProject, let onAddProject {
                GoatPrimaryButton("Add new project", action: onAddProject)
                    .padding(.top, 4)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }

    private func noSearchMatchView(_ state: NewTaskProjectEmptyState) -> some View {
        VStack(spacing: 8) {
            Text(state.title)
                .font(.system(size: 18, weight: .bold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(state.detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
    }

    private var rowDivider: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
    }

    // MARK: - Actions

    private func startWithoutProject(environmentId: String) async {
        guard !isStartingLocation else { return }
        isStartingLocation = true
        defer { isStartingLocation = false }
        let outcome = await flow.startWithoutProject(environmentId: environmentId, retargeting: retargetDraftId)
        handleStartOutcome(outcome)
    }

    private func startInFolder(path: String, environmentId: String) async {
        guard !isStartingLocation else { return }
        isStartingLocation = true
        defer { isStartingLocation = false }
        let outcome = await flow.startFromFolder(path: path, environmentId: environmentId, retargeting: retargetDraftId)
        handleStartOutcome(outcome)
    }

    private func handleStartOutcome(_ outcome: NewTaskPickerSelectionOutcome) {
        switch outcome {
        case .retargeted:
            onBack()
        case .opened(let route):
            onOpenDraft(route)
        case .cancelled, .failed:
            break
        }
    }
}
