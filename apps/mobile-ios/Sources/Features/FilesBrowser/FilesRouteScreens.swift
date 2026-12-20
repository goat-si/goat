import SwiftUI

struct FilesRouteScreen: View {
    @State private var viewModel: FilesBrowserViewModel
    init(context: GoatFilesContext, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: FilesBrowserViewModel(context: context, client: client))
    }
    var body: some View { FilesBrowserView(viewModel: viewModel) }
}

struct FileRouteScreen: View {
    @State private var viewModel: FileScreenViewModel
    private let inspector: FileInspectorControls?
    private let line: Int?

    /// `machineName` labels the disconnected notice (RN `WorkspaceFilePreviewError.tsx:30`); `inspector` carries the
    /// shell's files-inspector controls in iPad split view (RN `ThreadFilesHeaders.tsx:96-118`).
    init(
        context: GoatFilesContext, path: String, line: Int?, client: any GoatCoreClientProtocol,
        machineName: String? = nil, inspector: FileInspectorControls? = nil
    ) {
        self.inspector = inspector
        self.line = line
        let scope = FilesScope(
            environmentId: context.environmentId, threadId: context.threadId, projectId: context.projectId, cwd: context.cwd
        )
        let model = FileScreenViewModel(scope: scope, client: client, path: path, line: line, context: context)
        if let machineName, !machineName.isEmpty { model.environmentLabel = machineName }
        _viewModel = State(initialValue: model)
    }
    var body: some View {
        // The same file at another line keeps this screen (`GoatRoute.screenIdentity`) and moves to the line.
        FileScreen(viewModel: viewModel, inspector: inspector)
            .onChange(of: line) { _, line in viewModel.showLine(line) }
    }
}

/// A folder opened as a file route: the Files browser alone, without the file screen's title and menu.
struct DirectoryFileScreen: View {
    @State private var viewModel: FilesBrowserViewModel
    init(viewModel: FilesBrowserViewModel) {
        _viewModel = State(initialValue: viewModel)
    }
    var body: some View { FilesBrowserView(viewModel: viewModel) }
}
