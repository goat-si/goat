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
}

/// What the files inspector shows: the files tree, and the file open beside it (RN `ThreadFileNavigatorPane`).
public struct WorkspaceFilesInspectorContent: Equatable, Sendable {
    public let context: GoatFilesContext
    public let selectedPath: String?
}

/// The iPad sidebar while the inspector may suppress it: RN derives the suppression and never changes the person's
/// sidebar choice (`lib/layout.ts:308-322`).
enum WorkspaceSidebarChoice {
    static func shown(preferred: NavigationSplitViewVisibility, suppressed: Bool) -> NavigationSplitViewVisibility {
        suppressed ? .detailOnly : preferred
    }

    /// The person's choice after the split view writes `written`.
    static func afterWrite(
        _ written: NavigationSplitViewVisibility, preferred: NavigationSplitViewVisibility, suppressed: Bool
    ) -> NavigationSplitViewVisibility {
        suppressed ? preferred : written
    }
}

extension WorkspaceViewModel {
    public var inspectorLayout: WorkspaceInspectorLayout {
        .resolve(usesColumns: navigator.usesColumns, viewportWidth: inspectorViewportWidth)
    }

    /// The tree the workspace page on top asks for. A thread shows its files once its header's Files asked for them
    /// (RN keys `inspectorSelection` by thread, `ThreadRouteScreen.tsx:690-706`); the Files and File screens always
    /// keep the navigator beside them, with the open file selected (`ThreadFilesRouteScreen.tsx:741-749`).
    public var filesInspector: WorkspaceFilesInspectorContent? {
        guard inspectorLayout.supported, let top = navigator.path.last else { return nil }
        switch top {
        case .thread(.existing(let ref)) where filesInspectorThread == ref:
            return WorkspaceFilesInspectorContent(context: GoatFilesContext(ref), selectedPath: nil)
        case .threadFiles(let context):
            return WorkspaceFilesInspectorContent(context: context, selectedPath: nil)
        case .threadFile(let context, let path, _):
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

    /// RN hides the sidebar while the inspector would leave the page under 320 points (UIKit
    /// `minimumSecondaryColumnWidth: 320`, `createWorkspaceStackNavigator.ios.tsx:378`; `lib/layout.ts:308-320`).
    public var inspectorSuppressesSidebar: Bool {
        guard isFilesInspectorPresented else { return false }
        return inspectorViewportWidth - padSidebarWidth - inspectorLayout.idealWidth < WorkspaceInspectorLayout.minMainWidth
    }

    /// The thread header's Files with a column (RN `handleOpenFilesInspector` and `ThreadHeader.tsx:145-152`):
    /// open the column on this thread's files, or close it when it already shows them. Nil without room for the
    /// column, so the header pushes the Files screen (`ThreadGitControls.tsx:305-313`).
    func filesInspectorAction(for ref: GoatThreadRef) -> (() -> Void)? {
        guard inspectorLayout.supported else { return nil }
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
        let route = GoatRoute.threadFile(content.context, path: path)
        if case .threadFile = navigator.path.last, navigator.canOpen(.threadFile) {
            navigator.path[navigator.path.count - 1] = route
        } else {
            navigator.navigate(route)
        }
    }

    /// The thread chrome's destinations (the client for the Git bridge and View PR routing), with the files inspector
    /// when the shell has the column.
    func threadChromeDestinations(for ref: GoatThreadRef) -> ThreadChromeDestinations {
        .routed(through: navigator, thread: ref, client: client, openFilesInspector: filesInspectorAction(for: ref))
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
                onSelectFile: { workspace.selectInspectorFile($0) },
                onClose: { workspace.isFilesInspectorPresented = false }
            )
        }
    }
}

extension View {
    /// RN's files inspector is UIKit's inspector column (`createWorkspaceStackNavigator.ios.tsx:364-382,447-455`);
    /// SwiftUI's inspector is that column, sized by RN's rule (`lib/layout.ts:377-411`). Applied to the detail stack.
    func workspaceFilesInspector(_ workspace: WorkspaceViewModel) -> some View {
        modifier(WorkspaceFilesInspectorModifier(workspace: workspace))
    }
}

private struct WorkspaceFilesInspectorModifier: ViewModifier {
    let workspace: WorkspaceViewModel

    func body(content: Content) -> some View {
        content.inspector(isPresented: shown) {
            WorkspaceFilesInspectorColumn(workspace: workspace)
                // A file picked in the column is pushed on the detail stack; the push resolves its destination
                // through the inspector's context, so the column declares the route destinations too.
                .goatRouteDestinations()
                .inspectorColumnWidth(
                    min: WorkspaceInspectorLayout.minWidth,
                    ideal: workspace.inspectorLayout.idealWidth,
                    max: workspace.inspectorLayout.maxWidth
                )
        }
    }

    /// The column closes through Close files or the header's Files (RN `toggleAuxiliaryPane`); the system's own
    /// writes (it hides the column while the detail stack pushes a page) are ignored, so a file opened from the
    /// column keeps the column beside it (RN `ThreadFilesRouteScreen.tsx:741-749`).
    private var shown: Binding<Bool> {
        Binding(get: { workspace.isFilesInspectorPresented }, set: { _ in })
    }
}
