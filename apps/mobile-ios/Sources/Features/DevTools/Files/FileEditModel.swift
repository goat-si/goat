import Foundation
import Observation

/// One file being edited: the text, the version it started from, and what stopped the last save.
@Observable @MainActor
final class FileEditModel {
    enum Conflict: Equatable { case changed, deleted }

    let path: String
    private let scope: FilesScope
    private let client: any GoatWorkspaceFilesClientProtocol
    private(set) var original: String
    private var version: String?
    private var textFormat: WorkspaceFileTextFormat?
    /// Line endings are plain newlines here. The host restores the file's own from the text format.
    var draft: String
    private(set) var isSaving = false
    private(set) var conflict: Conflict?
    private(set) var errorMessage: String?

    init(scope: FilesScope, path: String, file: GoatEditableFile, client: any GoatWorkspaceFilesClientProtocol) {
        self.scope = scope
        self.path = path
        self.client = client
        version = file.version
        textFormat = file.textFormat
        let text = Self.plainNewlines(file.contents)
        original = text
        draft = text
    }

    var isDirty: Bool { draft != original }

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

/// Unsaved text outlives its screen: on iPad another file can take the screen's place at any time.
@MainActor
final class FileDraftStore {
    static let shared = FileDraftStore()

    private struct Key: Hashable {
        let scope: FilesScope
        let path: String
    }

    private var editors: [Key: FileEditModel] = [:]

    func editor(scope: FilesScope, path: String) -> FileEditModel? { editors[Key(scope: scope, path: path)] }
    func keep(_ editor: FileEditModel, scope: FilesScope) { editors[Key(scope: scope, path: editor.path)] = editor }
    func remove(scope: FilesScope, path: String) { editors[Key(scope: scope, path: path)] = nil }
}

// MARK: - File screen

extension FileScreenViewModel {
    /// Edit is offered for a whole text file in a thread's workspace, when this phone may write files there.
    var canEdit: Bool {
        guard editor == nil, canWriteFiles, loadedFile?.canBeSaved == true, case .content = state else { return false }
        return !path.hasPrefix("/") && !path.hasPrefix("~")
    }

    func loadWriteAccess() async {
        canWriteFiles = (try? await client.canWriteFiles(scope: scope)) ?? false
    }

    func beginEditing() {
        guard canEdit, let loadedFile, let filesClient = client as? any GoatWorkspaceFilesClientProtocol else { return }
        selectingText = false
        find = nil
        lineSelection = nil
        mode = .source
        let editor = FileEditModel(scope: scope, path: path, file: loadedFile, client: filesClient)
        drafts.keep(editor, scope: scope)
        self.editor = editor
    }

    func saveEdits() async { await finishSaving { await $0.save() } }
    func overwriteFile() async { await finishSaving { await $0.overwrite() } }

    private func finishSaving(_ save: (FileEditModel) async -> GoatEditableFile?) async {
        guard let editor, let saved = await save(editor) else { return }
        showText(saved)
        // Text typed while the save was on its way is still unsaved, so the editor stays open.
        guard !editor.isDirty else { return }
        endEditing()
    }

    func discardEdits() { endEditing() }

    /// Drops the draft and shows the file as it is on the computer.
    func reloadDiscardingEdits() async {
        endEditing()
        await load()
    }

    /// A screen that goes away keeps only a draft that would be lost.
    func screenDisappeared() {
        if let editor, !editor.isDirty, !editor.isSaving { endEditing() }
    }

    private func endEditing() {
        drafts.remove(scope: scope, path: path)
        editor = nil
    }
}
