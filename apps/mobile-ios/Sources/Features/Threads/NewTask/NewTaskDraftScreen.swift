import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Native SwiftUI port of RN `NewTaskDraftScreen.tsx`: hero/compact project & environment header,
/// Local / Worktree / New worktree workspace row, prompt-link & clone notices, no-model fallback,
/// and the floating draft composer capsule.
public struct NewTaskDraftScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Bindable private var viewModel: NewTaskDraftViewModel
    private let onNavigate: (GoatRoute) -> Void

    @State private var isLoadingBranches = false

    public init(
        viewModel: NewTaskDraftViewModel,
        onNavigate: @escaping (GoatRoute) -> Void
    ) {
        self.viewModel = viewModel
        self.onNavigate = onNavigate
    }

    private var heroContent: NewTaskDraftPresentation.HeroContent {
        NewTaskDraftPresentation.hero(
            isScratch: viewModel.isScratchDraft,
            projectTitle: viewModel.project?.title
        )
    }

    private var environmentContent: NewTaskDraftPresentation.EnvironmentControlContent {
        NewTaskDraftPresentation.environmentControl(
            label: viewModel.resolvedMachineLabel,
            kind: viewModel.environment?.kind ?? .desktop,
            isConnected: viewModel.isEnvironmentConnected
        )
    }

    private var alertPresented: Binding<Bool> {
        Binding(
            get: { viewModel.alert != nil },
            set: { presented in
                if !presented { viewModel.dismissAlert() }
            }
        )
    }

    private var branchLoadKey: String {
        let envID = viewModel.project?.environmentId ?? ""
        let projID = viewModel.project?.id ?? ""
        let mode = viewModel.workspace.mode.rawValue
        let hasBranch = viewModel.workspace.branch != nil ? "1" : "0"
        let connected = viewModel.isEnvironmentConnected ? "1" : "0"
        return "\(envID)|\(projID)|\(mode)|\(hasBranch)|\(connected)"
    }

    @State private var windowMetrics: ThreadWindowMetrics?

    public var body: some View {
        Group {
            if viewModel.isWaitingForInitialContext {
                Color.clear
            } else if viewModel.configuration == nil {
                noModelStateView
            } else {
                draftMainView
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            // Shown over both layouts: a draft that was not saved, projects that did not load.
            VStack(alignment: .leading, spacing: 4) {
                if let persistenceError = viewModel.persistenceError {
                    NewTaskDraftRetryBanner(message: persistenceError) { viewModel.retryPersistence() }
                }
                if let loadError = viewModel.flow.contextLoadError {
                    NewTaskDraftRetryBanner(message: loadError) {
                        Task { await viewModel.flow.refreshContext() }
                    }
                }
            }
        }
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea())
        .navigationTitle(usesCompactHeader ? "" : GoatL10n.sourceText("New thread"))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        .background { ThreadWindowMetricsReader(metrics: $windowMetrics) }
        #endif
        .toolbar { headerToolbar }
        .task {
            await viewModel.flow.reloadIfNeeded()
        }
        .task { await viewModel.takeDockMessage() }
        .task(id: branchLoadKey) {
            await loadBranchesIfNeeded()
        }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active {
                viewModel.flow.store.flush()
            }
        }
        .alert(viewModel.alert?.title ?? "", isPresented: alertPresented) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) {
                viewModel.dismissAlert()
            }
        } message: {
            if let message = viewModel.alert?.message {
                Text(message)
            }
        }
    }

    // MARK: - Main draft layout

    private var draftMainView: some View {
        GeometryReader { proxy in
            let placement = NewTaskDraftPresentation.contextPlacement(viewportHeight: proxy.size.height)

            VStack(spacing: 0) {
                if placement == .hero {
                    ScrollView(showsIndicators: false) {
                        let heroMinHeight = max(180, proxy.size.height - 200)
                        VStack(spacing: 0) {
                            Spacer(minLength: 24)
                            NewTaskDraftHeroView(
                                hero: heroContent,
                                environment: environmentContent,
                                isLocked: viewModel.isInteractionLocked,
                                onChooseProject: openProjectPicker,
                                onChooseEnvironment: openEnvironmentPicker
                            )
                            Spacer(minLength: 48)
                            Spacer(minLength: 0)
                        }
                        .frame(maxWidth: .infinity, minHeight: heroMinHeight)
                    }
                    #if os(iOS)
                    .scrollDismissesKeyboard(.interactively)
                    #endif
                } else {
                    Spacer(minLength: 0)
                }

                bottomDock(placement: placement)
            }
            .frame(maxWidth: AdaptiveSplitMetrics.chatContentMaxWidth, maxHeight: .infinity)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func bottomDock(placement: NewTaskDraftPresentation.ContextPlacement) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let notice = viewModel.draftNotice {
                NewTaskDraftNoticeBanner(notice: notice) {
                    viewModel.dismissNotice()
                }
            }

            if viewModel.isCloneBlocking {
                NewTaskDraftCloneBanner(
                    projectTitle: viewModel.project?.title,
                    cloneState: viewModel.project?.cloneState ?? .cloning
                )
            }

            if viewModel.unavailableModelReason != nil {
                Button {
                    onNavigate(.newTaskThreadSettings)
                } label: {
                    Text(GoatL10n.sourceText("Model unavailable. Open model settings."))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.focus.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
            }

            if placement == .compact {
                NewTaskDraftCompactContextRow(
                    hero: heroContent,
                    environment: environmentContent,
                    isLocked: viewModel.isInteractionLocked,
                    onChooseProject: openProjectPicker,
                    onChooseEnvironment: openEnvironmentPicker
                )
            }

            if viewModel.canChooseWorkspace {
                NewTaskDraftWorkspaceRow(
                    workspaceMode: viewModel.workspace.mode,
                    worktreePath: viewModel.workspace.worktreePath,
                    branchName: viewModel.workspace.branch?.name,
                    startFromOrigin: viewModel.workspace.startFromOrigin,
                    isLoadingBranches: isLoadingBranches,
                    isGitRepository: viewModel.project?.isGitRepository ?? false,
                    isLocked: viewModel.isInteractionLocked,
                    onToggleMode: { viewModel.toggleWorkspaceMode() },
                    onChooseBranch: openBranchPicker
                )
            }

            if let reason = viewModel.sendBlockReason, !viewModel.isCloneBlocking {
                Text(reason)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 2)
            }

            NewTaskDraftComposer(
                viewModel: viewModel,
                onNavigate: onNavigate
            )
        }
        .padding(.horizontal, ComposerCapsuleStyle.horizontalScreenInset)
        .padding(.top, 6)
        .padding(.bottom, 10)
    }

    // MARK: - No-model fallback (RN NewTaskDraftScreen.tsx:1164-1199)

    private var noModelStateView: some View {
        VStack(alignment: .leading, spacing: 12) {
            Spacer(minLength: 0)

            NewTaskDraftEnvironmentControl(
                content: environmentContent,
                isDisabled: viewModel.isInteractionLocked,
                action: openEnvironmentPicker
            )

            Text(
                NewTaskDraftPresentation.noModelMessage(
                    isConnected: viewModel.isEnvironmentConnected,
                    hasCatalog: viewModel.environmentModels != nil,
                    machineLabel: viewModel.resolvedMachineLabel,
                    isSaved: viewModel.persistenceError == nil
                )
            )
            .font(GoatTokens.Typography.body)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)

            noModelEditor
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading)
    }

    @ViewBuilder
    private var noModelEditor: some View {
        Group {
            #if os(iOS)
            ComposerTextEditor(
                text: $viewModel.composerText,
                placeholder: GoatL10n.sourceText("Ask anything"),
                textColor: UIColor(palette.foreground.color),
                placeholderColor: UIColor(palette.iconMuted.color),
                tintColor: UIColor(palette.focus.color),
                enterBehavior: .newline,
                onSubmit: { _ in }
            )
            #else
            TextField(
                "",
                text: $viewModel.composerText,
                prompt: Text(GoatL10n.sourceText("Ask anything")).foregroundStyle(palette.iconMuted.color),
                axis: .vertical
            )
            .textFieldStyle(.plain)
            .lineLimit(3...6)
            .font(.system(size: 16, weight: .regular))
            .foregroundStyle(palette.foreground.color)
            .tint(palette.focus.color)
            .accessibilityLabel(GoatL10n.sourceText("Ask anything"))
            #endif
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(minHeight: 64, alignment: .topLeading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    // MARK: - Navigation & loading helpers

    private var usesCompactHeader: Bool {
        #if os(iOS)
        if #available(iOS 26.0, *) { return UIDevice.current.userInterfaceIdiom == .phone }
        #endif
        return false
    }

    /// Laid out as the header of an open thread, so nothing moves when the first message makes this one.
    @ToolbarContentBuilder
    private var headerToolbar: some ToolbarContent {
        #if os(iOS)
        if #available(iOS 26.0, *), usesCompactHeader {
            ToolbarItem(placement: .topBarLeading) {
                ThreadCompactTitle(
                    title: GoatL10n.sourceText("New thread"),
                    subtitle: viewModel.isScratchDraft ? GoatL10n.sourceText("No project") : viewModel.project?.title,
                    width: ThreadHeaderLayout.titleWidth(
                        usableWidth: windowMetrics?.usableWidth ?? ThreadWindowMetrics.launchUsableWidth,
                        actions: ThreadHeaderCompactBudget.maxSlots
                    )
                )
            }
            .sharedBackgroundVisibility(.hidden)
        }
        #endif
        ToolbarItem(placement: Self.filesToolbarPlacement) {
            HStack(spacing: ThreadHeaderCompactBudget.slotSpacing) {
                Menu {
                    if viewModel.canOpenFiles {
                        Button(action: openFiles) { Label(GoatL10n.sourceText("Open files"), systemImage: ThreadHeaderToolbar.symbol(for: .files(disabled: false))) }
                            .accessibilityIdentifier("new-task-files")
                    }
                    Button(action: showRequiresSavedThreadAlert) { Label(GoatL10n.sourceText("Git"), systemImage: ThreadHeaderToolbar.symbol(for: .git)) }
                } label: {
                    headerIcon(ThreadHeaderToolbar.symbol(for: .threadActions))
                }
                .buttonStyle(.plain)
                .disabled(viewModel.isInteractionLocked)
                .accessibilityLabel(GoatL10n.sourceText("More actions"))
                .frame(width: ThreadHeaderCompactBudget.slotWidth)
                Button(action: showRequiresSavedThreadAlert) { headerIcon("terminal", isMuted: true) }
                    .buttonStyle(.plain)
                    .disabled(viewModel.isInteractionLocked)
                    .accessibilityLabel(GoatL10n.sourceText("Terminal"))
                    .accessibilityHint(GoatL10n.sourceText("Available after the first message"))
            }
            .padding(.horizontal, ThreadHeaderCompactBudget.clusterPadding)
            .fixedSize()
        }
    }

    private func headerIcon(_ symbol: String, isMuted: Bool = false) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 15.5, weight: .medium))
            .foregroundStyle(palette.foreground.color.opacity(isMuted ? 0.35 : 1))
            .frame(width: ThreadHeaderCompactBudget.slotWidth, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }

    private static var filesToolbarPlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .primaryAction
        #endif
    }

    func openFiles() {
        guard !viewModel.isInteractionLocked, viewModel.canOpenFiles else { return }
        dismissKeyboard()
        onNavigate(.newTaskFiles)
    }

    private func showRequiresSavedThreadAlert() {
        viewModel.alert = NewTaskDraftAlert(
            title: GoatL10n.sourceText("Available after the first message"),
            message: GoatL10n.sourceText("This action needs a saved thread.")
        )
    }

    private func openProjectPicker() {
        guard !viewModel.isInteractionLocked else { return }
        dismissKeyboard()
        onNavigate(.newTaskProject(defaultMachine: false))
    }

    private func openEnvironmentPicker() {
        guard !viewModel.isInteractionLocked else { return }
        dismissKeyboard()
        onNavigate(.newTaskEnvironment)
    }

    private func openBranchPicker() {
        guard !viewModel.isInteractionLocked, viewModel.project?.isGitRepository == true else { return }
        dismissKeyboard()
        onNavigate(.newTaskBranch)
    }

    private func loadBranchesIfNeeded() async {
        guard let project = viewModel.project,
              project.isGitRepository,
              viewModel.isEnvironmentConnected,
              viewModel.workspace.branch == nil
        else {
            isLoadingBranches = false
            return
        }
        isLoadingBranches = true
        defer { isLoadingBranches = false }
        await viewModel.loadInitialBranchIfNeeded()
    }

    private func dismissKeyboard() {
        #if os(iOS)
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        #endif
    }
}

struct NewTaskDraftNoticeBanner: View {
    @Environment(\.goatPalette) private var palette
    let notice: String
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "link")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)

            Text(notice)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)

            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(GoatL10n.sourceText("Dismiss notice"))
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .padding(.vertical, 6)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }
}

struct NewTaskDraftCloneBanner: View {
    @Environment(\.goatPalette) private var palette
    let projectTitle: String?
    let cloneState: NewTaskProjectOption.CloneState

    var body: some View {
        let isFailed = cloneState == .failed
        HStack(spacing: 12) {
            if isFailed {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.danger.color)
                    .accessibilityHidden(true)
            } else {
                ProgressView()
                    .controlSize(.small)
                    .tint(palette.iconMuted.color)
            }

            VStack(alignment: .leading, spacing: 2) {
                Text(NewTaskDraftPresentation.cloneBannerTitle(projectTitle: projectTitle, cloneState: cloneState))
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(isFailed ? palette.danger.color : palette.foreground.color)
                    .lineLimit(1)
                Text(GoatL10n.sourceText("Wait for the project clone to finish."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(
                    isFailed ? palette.danger.color : palette.border.color,
                    lineWidth: GoatTokens.Layout.borderWidth
                )
        )
    }
}
