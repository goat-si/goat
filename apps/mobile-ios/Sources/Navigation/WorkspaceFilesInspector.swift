import SwiftUI

/// When the iPad workspace has a files inspector column and how wide it is: RN `deriveFileInspectorPaneLayout`
/// and `constrainAuxiliaryPaneWidth` (`lib/layout.ts:74-79,377-411`). The column needs split view and a window of at
/// least 820 points; it starts at 40% of the window, between 260 points and the smaller of 60% of the window or the
/// window less the 320-point main column.
public struct WorkspaceInspectorLayout: Equatable, Sendable {
    public static let minWidth: CGFloat = 260
    static let minViewportWidth: CGFloat = 820
    static let minMainWidth: CGFloat = 320

    public let supported: Bool
    public let idealWidth: CGFloat
    public let maxWidth: CGFloat

    public static func resolve(usesColumns: Bool, viewportWidth: CGFloat) -> WorkspaceInspectorLayout {
        let width = max(0, viewportWidth)
        guard usesColumns, width >= minViewportWidth else {
            // No column; the bounds stay valid for `inspectorColumnWidth`.
            return WorkspaceInspectorLayout(supported: false, idealWidth: minWidth, maxWidth: minWidth)
        }
        let maxWidth = max(minWidth, min(width * 0.6, width - minMainWidth))
        let ideal = min(max((width * 0.4).rounded(), minWidth), maxWidth)
        return WorkspaceInspectorLayout(supported: true, idealWidth: ideal, maxWidth: maxWidth)
    }

    /// RN's iPad list column: 32% of the window between 280 and 380 points (`lib/layout.ts:24-25,193-216`), which
    /// RN gives the split view as its preferred primary column width (`createWorkspaceStackNavigator.ios.tsx:314,377`).
    static let listPaneMinWidth: CGFloat = 280
    static let listPaneMaxWidth: CGFloat = 380

    static func listPaneWidth(viewportWidth: CGFloat) -> CGFloat {
        min(max((max(0, viewportWidth) * 0.32).rounded(), listPaneMinWidth), listPaneMaxWidth)
    }
}

/// What the files inspector shows: the files tree, and the file open beside it (RN `ThreadFileNavigatorPane`).
public struct WorkspaceFilesInspectorContent: Equatable, Sendable {
    public let context: GoatFilesContext
    public let selectedPath: String?
}

/// The iPad sidebar while the inspector may suppress it: RN derives the suppression and never changes the person's
/// sidebar choice (`lib/layout.ts:308-322`). RN shows the sidebar beside the page, never over it (`sidebarDisplayMode`
/// gives `oneBesideSecondary` off dual-screen devices, `createWorkspaceStackNavigator.ios.tsx:342-354,733-736`).
enum WorkspaceSidebarChoice {
    /// The shown sidebar: beside the page. `.all` lets the split view put it over the page in portrait.
    static let visible: NavigationSplitViewVisibility = .doubleColumn

    static func shown(preferred: NavigationSplitViewVisibility, suppressed: Bool) -> NavigationSplitViewVisibility {
        suppressed ? .detailOnly : preferred
    }

    /// The person's choice after the split view writes `written`: hidden, or shown beside the page.
    static func afterWrite(
        _ written: NavigationSplitViewVisibility, preferred: NavigationSplitViewVisibility, suppressed: Bool
    ) -> NavigationSplitViewVisibility {
        if suppressed { return preferred }
        return written == .detailOnly ? .detailOnly : visible
    }

    /// The split view showed the sidebar while the files column needs the room (it does so when the column opens
    /// over a sidebar already hidden), so the shell tells it again.
    static func needsReassert(written: NavigationSplitViewVisibility, suppressed: Bool) -> Bool {
        suppressed && written != .detailOnly
    }
}

extension WorkspaceViewModel {
    public var inspectorLayout: WorkspaceInspectorLayout {
        .resolve(usesColumns: navigator.usesColumns, viewportWidth: inspectorViewportWidth)
    }

    /// The tree the workspace page on top asks for. A thread shows its files once its header's Files asked for them
    /// (RN keys `inspectorSelection` by thread, `ThreadRouteScreen.tsx:690-706`); the Files and File screens always
    /// keep the navigator beside them, with the open file selected (`ThreadFilesRouteScreen.tsx:741-749`). Project
    /// Files has no thread, so RN draws its own browser there without the column (`ThreadFilesRouteScreen.tsx:366`);
    /// a project file it opens (RN `NewTaskFile`, the same file screen) does keep the column.
    public var filesInspector: WorkspaceFilesInspectorContent? {
        guard inspectorLayout.supported, let top = navigator.path.last else { return nil }
        switch top {
        case .thread(.existing(let ref)) where filesInspectorThread == ref:
            return WorkspaceFilesInspectorContent(context: GoatFilesContext(ref), selectedPath: nil)
        case .threadFiles(let context):
            return WorkspaceFilesInspectorContent(context: context, selectedPath: nil)
        case .threadFile(let context, let path, _):
            return WorkspaceFilesInspectorContent(context: context, selectedPath: path)
        // RN `NewTaskFile` is the same file screen, with the draft project's files (`Stack.tsx:874-878`).
        case .newTaskFile(let path):
            guard let context = draftFilesContext?() else { return nil }
            return WorkspaceFilesInspectorContent(context: context, selectedPath: path)
        default:
            return nil
        }
    }

    /// RN `inspectorVisible`: a registered tree and the column not closed (`workspace-inspector-pane.tsx:31-34`).
    /// Setting false is the pane's Close files and the column's own dismissal (RN `toggleAuxiliaryPane`).
    public var isFilesInspectorPresented: Bool {
        get { filesInspector != nil && filesInspectorPreferredVisible }
        set { filesInspectorPreferredVisible = newValue }
    }

    /// RN hides the sidebar while the inspector would leave the page under 320 points next to RN's list column (UIKit
    /// `minimumSecondaryColumnWidth: 320`, `createWorkspaceStackNavigator.ios.tsx:378`; `lib/layout.ts:305-319`), after the
    /// horizontal safe area and with the column's drawn width, which the person can drag (P14B-04).
    public var inspectorSuppressesSidebar: Bool {
        guard isFilesInspectorPresented else { return false }
        let sidebar = WorkspaceInspectorLayout.listPaneWidth(viewportWidth: inspectorViewportWidth)
        let column = inspectorColumnWidth ?? inspectorLayout.idealWidth
        return inspectorViewportWidth - inspectorHorizontalSafeArea - sidebar - column < WorkspaceInspectorLayout.minMainWidth
    }

    /// The detail bar's Toggle sidebar: the person's sidebar choice after the tap. While the inspector suppresses the
    /// sidebar, the button closes the inspector and shows the sidebar (RN `togglePrimarySidebar`,
    /// `AdaptiveWorkspaceLayout.tsx:401-411`); otherwise it flips the choice.
    func toggledPadSidebar(from preferred: NavigationSplitViewVisibility) -> NavigationSplitViewVisibility {
        if inspectorSuppressesSidebar {
            filesInspectorPreferredVisible = false
            return WorkspaceSidebarChoice.visible
        }
        return preferred == .detailOnly ? WorkspaceSidebarChoice.visible : .detailOnly
    }

    /// The thread header's Files with a column (RN `handleOpenFilesInspector` and `ThreadHeader.tsx:145-152`):
    /// open the column on this thread's files, or close it when it already shows them. Nil without room for the
    /// column, so the header pushes the Files screen (`ThreadGitControls.tsx:305-313`).
    func filesInspectorAction(for ref: GoatThreadRef) -> (() -> Void)? {
        guard inspectorLayout.supported, !isDemoMode else { return nil }
        return { [weak self] in
            guard let self else { return }
            if self.isFilesInspectorPresented, self.filesInspector?.context == GoatFilesContext(ref) {
                self.filesInspectorPreferredVisible = false
            } else {
                self.filesInspectorThread = ref
                self.filesInspectorPreferredVisible = true
            }
        }
    }

    /// A file picked in the column opens as `ThreadFile` (RN `handleSelectInspectorFile`, `ThreadRouteScreen.tsx:
    /// 713-727`). React Navigation 7 updates the focused `ThreadFile` in place, so files do not stack up.
    public func selectInspectorFile(_ path: String) {
        guard let content = filesInspector else { return }
        // A draft has no thread: RN pushes the next file as another `NewTaskFile` (`ThreadFilesRouteScreen.tsx:703-712`).
        if case .newTaskFile = navigator.path.last {
            navigator.navigate(.newTaskFile(path: path))
            return
        }
        let route = GoatRoute.threadFile(content.context, path: path)
        let replacesTop: Bool
        switch navigator.path.last {
        case .threadFile: replacesTop = true
        // RN replaces the Files page that shows the thread beside the column (`ThreadFilesRouteScreen.tsx:421-423`).
        case .threadFiles(let context): replacesTop = threadFilesPageThread(context) != nil
        default: replacesTop = false
        }
        if replacesTop, navigator.canOpen(.threadFile) {
            navigator.path[navigator.path.count - 1] = route
        } else {
            navigator.navigate(route)
        }
    }

    /// The thread a `ThreadFiles` page draws in place of its own browser, or nil when it draws the browser. With the
    /// column and a thread, RN's Files page is the thread with the tree in the column (`ThreadFilesRouteScreen.tsx:
    /// 366,455-476`).
    func threadFilesPageThread(_ context: GoatFilesContext) -> GoatThreadRef? {
        guard inspectorLayout.supported, let threadId = context.threadId else { return nil }
        return GoatThreadRef(environmentId: context.environmentId, threadId: threadId)
    }

    /// The Files column's header subtitle (RN `thread-file-navigator-pane.tsx:205-206`): the project the files belong to.
    /// A thread's column names the thread's project, else "Files" (RN `selectedThreadProject?.title ?? "Files"`,
    /// `ThreadRouteScreen.tsx:746`).
    func filesInspectorSubtitle(for context: GoatFilesContext) -> String? {
        func present(_ value: String?) -> String? {
            guard let value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            return value
        }
        if let name = present(context.projectName) { return name }
        // RN `matchedProject?.title` (`ThreadFilesRouteScreen.tsx:299-322`): the project by id on the context's machine,
        // named by the workspace's threads in it (P15B-02).
        if let projectId = present(context.projectId), context.threadId == nil {
            let inProject = snapshot?.threads.first { $0.projectID == projectId && $0.machineID == context.environmentId }
            if let title = present(inProject?.projectTitle) ?? present(inProject?.projectName) { return title }
        }
        if let threadId = context.threadId {
            let threads = snapshot?.threads.filter { $0.id == threadId } ?? []
            let thread = threads.first { $0.machineID == context.environmentId } ?? threads.first
            if let title = present(thread?.projectTitle) ?? present(thread?.projectName) { return title }
        }
        return GoatL10n.sourceText("Files")
    }

    /// The file screen's split-view controls, or nil without the column (RN `FileHeader`,
    /// `ThreadFilesHeaders.tsx:96-118`): `sidebar.right` shows or hides the navigator (RN `toggleAuxiliaryPane`), and
    /// Return to chat replaces the file with its thread, or with the empty detail when it has none
    /// (`ThreadFilesRouteScreen.tsx:867-878`). A file opened over its own thread goes back to that page.
    func fileInspectorControls(for context: GoatFilesContext) -> FileInspectorControls? {
        guard inspectorLayout.supported else { return nil }
        return FileInspectorControls(
            isNavigatorVisible: isFilesInspectorPresented,
            toggleNavigator: { [weak self] in
                guard let self else { return }
                self.filesInspectorPreferredVisible = !self.isFilesInspectorPresented
            },
            returnToThread: { [weak self] in
                guard let self, !self.navigator.path.isEmpty else { return }
                guard let threadId = context.threadId else {
                    self.navigator.path.removeAll()
                    return
                }
                let thread = GoatRoute.thread(.existing(GoatThreadRef(environmentId: context.environmentId, threadId: threadId)))
                if self.navigator.openBotChat(insteadOf: thread, .replacingTop) != nil { return }
                if self.navigator.path.dropLast().last == thread {
                    self.navigator.path.removeLast()
                } else {
                    self.navigator.path[self.navigator.path.count - 1] = thread
                }
            }
        )
    }

    /// The thread chrome's destinations (the client for the Git bridge and View PR routing), with the files inspector
    /// when the shell has the column.
    func threadChromeDestinations(for ref: GoatThreadRef) -> ThreadChromeDestinations {
        .routed(
            through: navigator,
            thread: ref,
            client: client,
            openFilesInspector: filesInspectorAction(for: ref),
            startNewTask: .some(canStartNewTask ? { [weak self] in _ = self?.startNewTask() } : nil)
        )
    }
}

/// The files inspector column's content: the Files lane's navigator pane, wired to the workspace.
struct WorkspaceFilesInspectorColumn: View {
    let workspace: WorkspaceViewModel

    var body: some View {
        if let content = workspace.filesInspector {
            ThreadFileNavigatorPane(
                context: content.context,
                client: workspace.client,
                selectedPath: content.selectedPath,
                subtitle: workspace.filesInspectorSubtitle(for: content.context),
                onSelectFile: { workspace.selectInspectorFile($0) },
                onClose: { workspace.isFilesInspectorPresented = false }
            )
        }
    }
}

extension View {
    /// RN's files inspector is UIKit's inspector column (`createWorkspaceStackNavigator.ios.tsx:364-382,447-455`);
    /// SwiftUI's inspector is that column, sized by RN's rule (`lib/layout.ts:377-411`). Applied to the detail stack.
    /// A split view folded into one column has no place for it: opened there it is a sheet, and is missing once the columns are back.
    /// `mark` lies behind the column for as long as UIKit has it.
    func workspaceFilesInspector(_ workspace: WorkspaceViewModel, isFolded: Bool, mark: some View) -> some View {
        modifier(WorkspaceFilesInspectorModifier(workspace: workspace, isFolded: isFolded, mark: mark))
    }
}

private struct WorkspaceFilesInspectorModifier<Mark: View>: ViewModifier {
    let workspace: WorkspaceViewModel
    let isFolded: Bool
    let mark: Mark

    func body(content: Content) -> some View {
        content.inspector(isPresented: shown) {
            ZStack {
                mark
                WorkspaceFilesInspectorColumn(workspace: workspace)
            }
            // A file picked in the column is pushed on the detail stack; the push resolves its destination
            // through the inspector's context, so the column declares the route destinations too.
            .goatRouteDestinations()
            .inspectorColumnWidth(
                min: WorkspaceInspectorLayout.minWidth,
                ideal: workspace.inspectorLayout.idealWidth,
                max: workspace.inspectorLayout.maxWidth
            )
            // The drawn width feeds the sidebar rule (RN `nativeInspectorWidth`).
            .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { width in
                workspace.inspectorColumnWidth = width
            }
        }
    }

    /// The column closes through Close files or the header's Files (RN `toggleAuxiliaryPane`); the system's own
    /// writes (it hides the column while the detail stack pushes a page) are ignored, so a file opened from the
    /// column keeps the column beside it (RN `ThreadFilesRouteScreen.tsx:741-749`).
    private var shown: Binding<Bool> {
        Binding(get: { !isFolded && workspace.isFilesInspectorPresented }, set: { _ in })
    }
}

/// The `ThreadFiles` page (RN `ThreadFilesTreeScreen`): with the files column and a thread it is the thread, with
/// the tree in the column, which it reveals when it opens (`ThreadFilesRouteScreen.tsx:445-450,455-476`);
/// otherwise the Files lane's browser.
struct WorkspaceThreadFilesScreen: View {
    let context: GoatFilesContext
    let workspace: WorkspaceViewModel

    var body: some View {
        if let ref = workspace.threadFilesPageThread(context) {
            GoatRouteView(route: .thread(.existing(ref)))
                .onAppear { workspace.filesInspectorPreferredVisible = true }
        } else {
            FilesRouteScreen(context: context, client: workspace.client)
        }
    }
}
