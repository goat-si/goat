import SwiftUI

/// The iPad file navigator pane's state (RN `thread-file-navigator-pane.tsx:43-111`).
@Observable
@MainActor
public final class ThreadFileNavigatorModel {
    public private(set) var browser: FilesBrowserViewModel
    public private(set) var rootDirectoryPath: String?
    private var workspaceKey: String
    /// RN `entriesQuery.selectedPath`: the file last opened from the tree, or the folder New folder just made.
    private var treeSelection: String?
    private var seenCreatedFolder: String?
    private let client: any GoatCoreClientProtocol

    public init(context: GoatFilesContext, rootDirectoryPath: String? = nil, client: any GoatCoreClientProtocol) {
        self.client = client
        self.rootDirectoryPath = rootDirectoryPath
        workspaceKey = Self.key(context, rootDirectoryPath)
        browser = Self.makeBrowser(context: context, rootDirectoryPath: rootDirectoryPath, client: client)
    }

    /// The pane stays mounted across thread switches; another workspace starts with its own tree and an empty search
    /// (RN `:51-60`). The same workspace keeps its tree and query.
    public func show(context: GoatFilesContext, rootDirectoryPath: String?) {
        let key = Self.key(context, rootDirectoryPath)
        guard key != workspaceKey else { return }
        workspaceKey = key
        self.rootDirectoryPath = rootDirectoryPath
        treeSelection = nil
        browser = Self.makeBrowser(context: context, rootDirectoryPath: rootDirectoryPath, client: client)
    }

    /// RN `:97-103`: the open file marks the tree, except right after New folder selected the folder it made.
    public func highlightedPath(openFile: String?) -> String? {
        if let treeSelection,
           browser.scopedEntries.contains(where: { $0.kind == .directory && $0.path == treeSelection }) {
            return treeSelection
        }
        return openFile ?? treeSelection
    }

    public func openFile(_ path: String) {
        treeSelection = path
        browser.selectFile(path)
    }

    /// New folder selects the folder it made (RN `useWorkspaceNewFolder.tsx:61-77`); a cancelled sheet changes nothing.
    public func folderCreated() {
        guard let made = browser.lastCreatedFolder, made != seenCreatedFolder else { return }
        seenCreatedFolder = made
        treeSelection = made
    }

    /// RN `:104-111`: New folder works on the thread's workspace tree; a folder opened on its own has none.
    public var canCreateFolder: Bool { rootDirectoryPath == nil && browser.canWriteFiles }

    private static func key(_ context: GoatFilesContext, _ root: String?) -> String {
        [context.environmentId, context.cwd ?? "", root ?? "", context.threadId ?? "", context.projectId ?? ""]
            .joined(separator: "\u{1F}")
    }

    private static func makeBrowser(
        context: GoatFilesContext, rootDirectoryPath: String?, client: any GoatCoreClientProtocol
    ) -> FilesBrowserViewModel {
        let browser = FilesBrowserViewModel(context: context, client: client)
        if let rootDirectoryPath { browser.currentDirectoryPath = rootDirectoryPath }
        return browser
    }
}

/// The iPad file navigator in the workspace's inspector column (RN `thread-file-navigator-pane.tsx:181-232`):
/// Files with the project below, New folder, Close files, the system search bar and the tree. The shell mounts it in
/// its inspector column and passes the open file, the file route and the column's close action.
public struct ThreadFileNavigatorPane: View {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var model: ThreadFileNavigatorModel
    @State private var showNewFolder = false
    private let context: GoatFilesContext
    private let rootDirectoryPath: String?
    private let selectedPath: String?
    /// The header's subtitle, the files' project (RN `subtitle={props.projectName}`, `:205-206`); set by the shell.
    private let subtitle: String?
    private let onSelectFile: (String) -> Void
    private let onClose: () -> Void

    public init(
        context: GoatFilesContext,
        rootDirectoryPath: String? = nil,
        client: any GoatCoreClientProtocol,
        selectedPath: String?,
        subtitle: String? = nil,
        onSelectFile: @escaping (String) -> Void,
        onClose: @escaping () -> Void
    ) {
        _model = State(initialValue: ThreadFileNavigatorModel(context: context, rootDirectoryPath: rootDirectoryPath, client: client))
        self.context = context
        self.rootDirectoryPath = rootDirectoryPath
        self.selectedPath = selectedPath
        self.subtitle = subtitle
        self.onSelectFile = onSelectFile
        self.onClose = onClose
    }

    public var body: some View {
        @Bindable var browser = model.browser
        NavigationStack {
            FilesTreeContent(viewModel: browser, highlightedPath: model.highlightedPath(openFile: selectedPath), onOpenFile: { path in
                model.openFile(path)
                onSelectFile(path)
            }, onOpenMatch: { path, line in
                model.openFile(path)
                onSelectFile(path)
                // The shell puts the file in its place first. The same file at a line then keeps that place and scrolls.
                if case .threadFile(let opened, path, _) = navigator?.path.last {
                    navigator?.navigate(.threadFile(opened, path: path, line: line))
                }
            })
            .background(palette.screen.color.ignoresSafeArea())
            .searchable(text: $browser.searchQuery, prompt: GoatL10n.sourceText("Search files"))
            .filesSearchScopes($browser.searchMode)
            .navigationTitle(GoatL10n.sourceText("Files"))
            .modifier(FileNavigatorSubtitle(subtitle: subtitle))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItemGroup(placement: .primaryAction) {
                    if model.canCreateFolder {
                        Button { showNewFolder = true } label: { Image(systemName: "folder.badge.plus") }
                            .accessibilityLabel(GoatL10n.sourceText("New folder"))
                    }
                    Button(action: onClose) { Image(systemName: "xmark") }
                        .accessibilityLabel(GoatL10n.sourceText("Close files"))
                }
            }
            .tint(palette.foreground.color)
        }
        .overlay(alignment: .leading) {
            Rectangle().fill(palette.border.color).frame(width: GoatTokens.Layout.borderWidth).ignoresSafeArea()
        }
        .sheet(isPresented: $showNewFolder, onDismiss: { model.folderCreated() }) {
            NewFolderSheet(viewModel: browser, location: rootDirectoryPath ?? context.projectName ?? GoatL10n.sourceText("Workspace"))
        }
        .onChange(of: context) { _, next in model.show(context: next, rootDirectoryPath: rootDirectoryPath) }
        .onChange(of: rootDirectoryPath) { _, next in model.show(context: context, rootDirectoryPath: next) }
    }
}

/// iOS 26 shows the header's subtitle line; earlier systems show none, as RN's native header does.
private struct FileNavigatorSubtitle: ViewModifier {
    let subtitle: String?

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *), let subtitle {
            content.navigationSubtitle(subtitle)
        } else {
            content
        }
        #else
        content
        #endif
    }
}
