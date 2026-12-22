import SwiftUI
#if canImport(QuickLook)
import QuickLook
#endif

/// Which files a note may load (`packages/client-runtime/src/notes/embeds.ts:33-52` `resolveNoteFilePath`).
enum NoteFilePath {
    /// The attachment's path inside the notes folder, or nil for anything that is not a note attachment.
    static func resolve(notePath: String, source: String) -> String? {
        guard source.prefixMatch(of: #/[A-Za-z][A-Za-z0-9+.\-]*:/#) == nil, !source.hasPrefix("//") else { return nil }
        var segments = source.hasPrefix("/") ? [] : notePath.split(separator: "/").dropLast().map(String.init)
        for raw in source.split(separator: "/") where raw != "." {
            guard let segment = String(raw).removingPercentEncoding else { return nil }
            if segment == ".." {
                guard !segments.isEmpty else { return nil }
                segments.removeLast()
            } else {
                segments.append(segment)
            }
        }
        let path = segments.joined(separator: "/")
        return isAttachment(path) ? path : nil
    }

    /// `packages/contracts/src/notes.ts:253` `NoteAttachmentPath`: a content-hash name directly in the attachment folder.
    static func isAttachment(_ path: String) -> Bool {
        path.wholeMatch(of: #/\.attachments\/[0-9a-f]{16}\.[a-z0-9]{1,10}/#) != nil
    }
}

extension NoteDetailViewModel {
    var canLoadNoteFiles: Bool { client.canLoadNoteFiles(environmentID: environmentID) }

    /// Downloads the attachment a link or image in this note names.
    func loadNoteFile(_ source: String) async throws -> URL {
        guard let file = NoteFilePath.resolve(notePath: path, source: source) else {
            throw GoatCoreError.rpcFailure(message: NotesL10n.noteFileUnavailable())
        }
        return try await client.loadNoteFile(environmentID: environmentID, path: file)
    }
}

/// Gives rendered note markdown its image loader and its file opener. Images draw in place; any other attachment
/// downloads in the app and opens in the system viewer (RN `useNoteImageSource` and `useOpenNoteLink`).
private struct NoteFileLinksModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let viewModel: NoteDetailViewModel
    @State private var openedFile: URL?
    @State private var failure: String?
    @State private var download: Task<Void, Never>?

    func body(content: Content) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content
            .environment(\.threadWorkspaceMediaLoader, imageLoader)
            .environment(\.goatOpenFeedFile, fileOpener)
            #if canImport(QuickLook)
            .quickLookPreview($openedFile)
            #endif
            .alert(
                NotesL10n.couldNotOpenFile(locale: effectiveLocale),
                isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })
            ) {
                Button(GoatL10n.string(.actionDone, locale: effectiveLocale), role: .cancel) {}
            } message: {
                Text(failure ?? "")
            }
            .onDisappear { download?.cancel() }
    }

    private var imageLoader: (@MainActor @Sendable (String) async throws -> URL)? {
        guard viewModel.canLoadNoteFiles else { return nil }
        let viewModel = viewModel
        return { source in try await viewModel.loadNoteFile(source) }
    }

    private var fileOpener: (@MainActor @Sendable (String, Int?) -> Void)? {
        guard viewModel.canLoadNoteFiles else { return nil }
        return { source, _ in open(source) }
    }

    private func open(_ source: String) {
        download?.cancel()
        download = Task {
            do {
                let file = try await viewModel.loadNoteFile(source)
                if !Task.isCancelled { openedFile = file }
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}

extension View {
    func noteFileLinks(_ viewModel: NoteDetailViewModel) -> some View {
        modifier(NoteFileLinksModifier(viewModel: viewModel))
    }
}
