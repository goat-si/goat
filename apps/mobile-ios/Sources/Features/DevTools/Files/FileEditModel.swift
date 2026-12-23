import Foundation
import Observation

/// One file being edited: the text, the version it started from, and what stopped the last save.
@Observable @MainActor
final class FileEditModel {
    enum Conflict: Equatable { case changed, deleted }

    /// The file's path inside the workspace, the only kind the host saves to.
    let path: String
    private let scope: FilesScope
    private let client: any GoatWorkspaceFilesClientProtocol
    private(set) var original: String
    private(set) var version: String?
    private var textFormat: WorkspaceFileTextFormat?
    /// Line endings are plain newlines here. The host restores the file's own from the text format.
    var draft: String {
        didSet { if isDirty, !isDiscarded { drafts?.keep(self) } }
    }
    let draftKey: FileDraftStore.Key
    @ObservationIgnored private weak var drafts: FileDraftStore?
    /// The file as the last save left it.
    private(set) var saved: GoatEditableFile?
    private(set) var isDiscarded = false
    /// Grows when a save lands or the text is dropped, for the other screens that show this editor.
    private(set) var revision = 0
    private(set) var isSaving = false
    private(set) var conflict: Conflict?
    private(set) var errorMessage: String?

    init(
        scope: FilesScope, path: String, file: GoatEditableFile, client: any GoatWorkspaceFilesClientProtocol,
        drafts: FileDraftStore, draftKey: FileDraftStore.Key
    ) {
        self.scope = scope
        self.path = path
        self.drafts = drafts
        self.draftKey = draftKey
        self.client = client
        version = file.version
        textFormat = file.textFormat
        let text = Self.plainNewlines(file.contents)
        original = text
        draft = text
    }

    var isDirty: Bool { draft != original }

    /// Drops the text for good. A text view that reports its last change while it closes does not bring it back.
    func discard() {
        isDiscarded = true
        revision += 1
        drafts?.remove(self)
    }

    static func plainNewlines(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
    }

    /// Saves the draft and answers with the saved file, or nil when it was not saved. The draft always stays.
    func save() async -> GoatEditableFile? {
        await run { try await self.write(expecting: self.version) }
    }

    /// The person chose their text over what is on the computer now. The save still names the version it replaces, so a
    /// change made after the choice is a new conflict.
    func overwrite() async -> GoatEditableFile? {
        let chosen = conflict
        return await run {
            let current: GoatEditableFile
            do {
                current = try await self.client.readTextFile(scope: self.scope, path: self.path)
            } catch let refusal as GoatFileRefusal where chosen == .deleted && refusal.reason == "deleted_on_disk" {
                return try await self.write(expecting: nil)
            }
            guard chosen != .deleted else {
                // Someone made the file again after it was deleted. That text was never shown.
                self.conflict = .changed
                return nil
            }
            guard current.canBeSaved else {
                throw GoatCoreError.rpcFailure(message: FilesL10n.text(
                    "The file on the computer can no longer be edited here.", ko: "컴퓨터에 있는 파일을 더는 여기에서 편집할 수 없어요."
                ))
            }
            self.textFormat = current.textFormat
            return try await self.write(expecting: current.version)
        }
    }

    private func run(_ operation: () async throws -> GoatEditableFile?) async -> GoatEditableFile? {
        guard !isSaving else { return nil }
        isSaving = true
        conflict = nil
        errorMessage = nil
        defer { isSaving = false }
        do {
            return try await operation()
        } catch is CancellationError {
            return nil
        } catch let refusal as GoatFileRefusal where refusal.reason == "changed_on_disk" {
            return await landedAnyway()
        } catch let refusal as GoatFileRefusal where refusal.reason == "deleted_on_disk" {
            conflict = .deleted
        } catch {
            errorMessage = error.localizedDescription
        }
        return nil
    }

    private var sent = ""

    private func write(expecting expected: String?) async throws -> GoatEditableFile {
        let text = draft
        sent = text
        let saved = try await client.saveTextFile(
            scope: scope, path: path, contents: text, expectedVersion: expected, textFormat: textFormat
        )
        return accept(GoatEditableFile(contents: text, version: saved, textFormat: textFormat))
    }

    private func accept(_ file: GoatEditableFile) -> GoatEditableFile {
        original = sent
        version = file.version
        saved = file
        revision += 1
        return file
    }

    /// A save whose answer was lost is sent again and finds its own text on disk. That is a success.
    private func landedAnyway() async -> GoatEditableFile? {
        if let current = try? await client.readTextFile(scope: scope, path: path), current.canBeSaved,
           Self.plainNewlines(current.contents) == sent {
            return accept(current)
        }
        conflict = .changed
        return nil
    }
}

/// Unsaved text outlives its screen: on iPad another file can take the screen's place at any time. An editor puts itself
/// back here with every unsaved change, so a screen that is done with it cannot drop what is typed on another one.
@MainActor
final class FileDraftStore {
    static let shared = FileDraftStore()

    struct Key: Hashable {
        let scope: FilesScope
        let path: String
    }

    private var editors: [Key: FileEditModel] = [:]

    func editor(scope: FilesScope, path: String) -> FileEditModel? { editors[Key(scope: scope, path: path)] }
    func keep(_ editor: FileEditModel) { editors[editor.draftKey] = editor }
    func remove(_ editor: FileEditModel) {
        if editors[editor.draftKey] === editor { editors[editor.draftKey] = nil }
    }
}

// MARK: - File screen

extension FileScreenViewModel {
    /// Edit is offered for a whole text file in a thread's workspace, when this phone may write files there.
    var canEdit: Bool {
        guard editor == nil, canWriteFiles, loadedFile?.canBeSaved == true, case .content = state else { return false }
        return editablePath != nil
    }

    /// The file's path inside the workspace. Links in chat name files by their full path, which the host does not save to.
    private var editablePath: String? {
        if path.hasPrefix("~") || path.split(whereSeparator: { "/\\".contains($0) }).contains("..") { return nil }
        if let inside = FileMediaReference.reference(path: path, workspaceRoot: workspaceRoot).relativePath { return inside }
        // An absolute path stays as it is without a root. One that is inside it was answered above.
        return FileMediaReference.resolvedPath(path, workspaceRoot: "/") == path ? nil : path
    }

    func loadWriteAccess() async {
        canWriteFiles = (try? await client.canWriteFiles(scope: scope)) ?? false
    }

    func beginEditing() {
        guard canEdit, let loadedFile, let editablePath, let filesClient = client as? any GoatWorkspaceFilesClientProtocol else { return }
        selectingText = false
        find = nil
        lineSelection = nil
        mode = .source
        // Another window may have started on this file since this screen opened.
        if let kept = drafts.editor(scope: scope, path: path) {
            if kept.isDirty || kept.isSaving || kept.version == loadedFile.version {
                editor = kept
                return
            }
            // Nothing was typed there, and it started from an older text.
            kept.discard()
        }
        let editor = FileEditModel(
            scope: scope, path: editablePath, file: loadedFile, client: filesClient,
            drafts: drafts, draftKey: FileDraftStore.Key(scope: scope, path: path)
        )
        drafts.keep(editor)
        self.editor = editor
    }

    func saveEdits() async { await finishSaving { await $0.save() } }
    func overwriteFile() async { await finishSaving { await $0.overwrite() } }

    private func finishSaving(_ save: (FileEditModel) async -> GoatEditableFile?) async {
        guard let editor, let saved = await save(editor) else { return }
        showText(saved)
        // Text typed while the save was on its way is still unsaved, so the editor stays open.
        guard !editor.isDirty else { return }
        drafts.remove(editor)
        self.editor = nil
    }

    /// The editor was saved or dropped on another screen that shows it too.
    func followEditor() {
        guard let editor else { return }
        if editor.isDiscarded {
            self.editor = nil
        } else if let saved = editor.saved {
            showText(saved)
            if !editor.isDirty { self.editor = nil }
        }
    }

    func discardEdits() {
        editor?.discard()
        editor = nil
    }

    /// Drops the draft and shows the file as it is on the computer.
    func reloadDiscardingEdits() async {
        discardEdits()
        await load()
    }

    /// A screen that goes away keeps only a draft that would be lost.
    func screenDisappeared() {
        guard let editor, !editor.isDirty, !editor.isSaving else { return }
        drafts.remove(editor)
        self.editor = nil
    }
}
