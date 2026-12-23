import CryptoKit
import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Unsaved text outlives its screen: on iPad another file can take the screen's place at any time. An editor puts itself
/// back here with every unsaved change, so a screen that is done with it cannot drop what is typed on another one.
///
/// The app's own store also keeps the text on disk with the version it started from, because the system can end the app at any
/// time. A save after that still names this version, so a file that changed meanwhile is not overwritten.
@MainActor
final class FileDraftStore {
    static let shared = FileDraftStore(folder: defaultFolder)

    struct Key: Hashable {
        let scope: FilesScope
        let path: String
    }

    private var editors: [Key: FileEditModel] = [:]
    private let disk: FileDraftDisk?
    /// Editors whose text changed since it was last written.
    private var unwritten: Set<Key> = []
    private var writing: Task<Void, Never>?
    private nonisolated(unsafe) var observers: [any NSObjectProtocol] = []

    /// Without a folder the text lives as long as the app runs.
    init(folder: URL? = nil) {
        disk = folder.map(FileDraftDisk.init)
        #if canImport(UIKit)
        guard disk != nil else { return }
        // The system ends an app in the background without a word.
        for name in [UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification, UIApplication.willTerminateNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.flush() }
            })
        }
        #endif
    }

    deinit { for observer in observers { NotificationCenter.default.removeObserver(observer) } }

    private static var defaultFolder: URL {
        // Tests share the app's storage, and the text of one must not open in the next.
        if NSClassFromString("XCTestCase") != nil {
            return FileManager.default.temporaryDirectory.appendingPathComponent("goat-file-drafts-\(UUID().uuidString)", isDirectory: true)
        }
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        return support.appendingPathComponent("goat-file-drafts", isDirectory: true)
    }

    /// The editor of this file, or the one an earlier run of the app left.
    func editor(scope: FilesScope, path: String, client: (any GoatWorkspaceFilesClientProtocol)?) -> FileEditModel? {
        let key = Key(scope: scope, path: path)
        if let editor = editors[key] { return editor }
        guard let client, let record = disk?.record(of: key) else { return nil }
        let editor = FileEditModel(
            scope: scope, path: record.filePath,
            file: GoatEditableFile(contents: record.original, version: record.version, textFormat: record.textFormat),
            client: client, drafts: self, draftKey: key, draft: record.draft
        )
        editors[key] = editor
        return editor
    }

    func keep(_ editor: FileEditModel) {
        editors[editor.draftKey] = editor
        textChanged(editor)
    }

    /// The text, or the version it starts from, is another one now.
    func textChanged(_ editor: FileEditModel) {
        guard let disk, editors[editor.draftKey] === editor else { return }
        guard editor.isDirty else {
            unwritten.remove(editor.draftKey)
            disk.remove(editor.draftKey)
            return
        }
        unwritten.insert(editor.draftKey)
        guard writing == nil else { return }
        // Once for many keys, but never put off by further typing.
        writing = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(400))
            self?.write()
        }
    }

    func remove(_ editor: FileEditModel) {
        guard editors[editor.draftKey] === editor else { return }
        editors[editor.draftKey] = nil
        unwritten.remove(editor.draftKey)
        disk?.remove(editor.draftKey)
    }

    /// The computer was removed from this phone.
    func removeDrafts(environmentID: String) {
        for (key, editor) in editors where key.scope.environmentId == environmentID { editor.discard() }
        disk?.removeAll(environmentID: environmentID)
    }

    /// Everything typed so far is on disk when this returns.
    func flush() {
        write()
        disk?.wait()
    }

    private func write() {
        writing?.cancel()
        writing = nil
        for key in unwritten { if let editor = editors[key] { disk?.write(FileDraftRecord(editor)) } }
        unwritten = []
    }
}

/// One unsaved text as it is stored.
struct FileDraftRecord: Codable, Equatable, Sendable {
    let environmentID: String
    let threadID: String?
    let projectID: String?
    let cwd: String?
    /// The path the screen opened.
    let path: String
    /// The same file inside the workspace, which is what the host saves to.
    let filePath: String
    let original: String
    let draft: String
    let version: String?
    let encoding: String?
    let bom: Bool?
    let lineEnding: String?

    @MainActor init(_ editor: FileEditModel) {
        let scope = editor.draftKey.scope
        environmentID = scope.environmentId
        threadID = scope.threadId
        projectID = scope.projectId
        cwd = scope.cwd
        path = editor.draftKey.path
        filePath = editor.path
        original = editor.original
        draft = editor.draft
        version = editor.version
        encoding = editor.textFormat?.encoding
        bom = editor.textFormat?.bom
        lineEnding = editor.textFormat?.lineEnding
    }

    var key: FileDraftStore.Key {
        FileDraftStore.Key(scope: FilesScope(environmentId: environmentID, threadId: threadID, projectId: projectID, cwd: cwd), path: path)
    }

    var textFormat: WorkspaceFileTextFormat? {
        guard let encoding, let bom, let lineEnding else { return nil }
        return WorkspaceFileTextFormat(encoding: encoding, bom: bom, lineEnding: lineEnding)
    }
}

/// One folder for each computer with one file for each unsaved text. Everything happens in order on one queue, away from typing.
final class FileDraftDisk: Sendable {
    private let folder: URL
    private let queue = DispatchQueue(label: "goat.file-drafts", qos: .userInitiated)

    init(folder: URL) { self.folder = folder }

    private func file(of key: FileDraftStore.Key) -> URL {
        let parts = [key.scope.environmentId, key.scope.threadId, key.scope.projectId, key.scope.cwd, key.path]
        let name = parts.map { $0.map { "\($0.utf8.count):\($0)" } ?? "-" }.joined(separator: "|")
        return folder(ofComputer: key.scope.environmentId).appendingPathComponent(Self.hash(name) + ".json")
    }

    private func folder(ofComputer id: String) -> URL { folder.appendingPathComponent(Self.hash(id), isDirectory: true) }

    private static func hash(_ text: String) -> String { SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined() }

    private static func read(_ file: URL) -> FileDraftRecord? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        do { return try JSONDecoder().decode(FileDraftRecord.self, from: data) } catch {
            GoatCoreLog.warning("An unsaved file text could not be read back: \(error)")
            return nil
        }
    }

    func record(of key: FileDraftStore.Key) -> FileDraftRecord? {
        queue.sync { Self.read(file(of: key)).flatMap { $0.key == key ? $0 : nil } }
    }

    func write(_ record: FileDraftRecord) {
        queue.async { [self] in
            do {
                let file = file(of: record.key)
                try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
                var options: Data.WritingOptions = [.atomic]
                #if os(iOS)
                // The app may be asked to write while the phone is locked.
                options.insert(.completeFileProtectionUntilFirstUserAuthentication)
                #endif
                try JSONEncoder().encode(record).write(to: file, options: options)
            } catch {
                GoatCoreLog.warning("An unsaved file text could not be stored: \(error)")
            }
        }
    }

    func remove(_ key: FileDraftStore.Key) {
        queue.async { [self] in
            let file = file(of: key)
            guard FileManager.default.fileExists(atPath: file.path) else { return }
            do { try FileManager.default.removeItem(at: file) } catch {
                GoatCoreLog.warning("A file text that is no longer needed could not be deleted: \(error)")
            }
        }
    }

    func removeAll(environmentID: String) {
        queue.sync {
            let folder = folder(ofComputer: environmentID)
            guard FileManager.default.fileExists(atPath: folder.path) else { return }
            do { try FileManager.default.removeItem(at: folder) } catch {
                GoatCoreLog.warning("The unsaved file texts of a removed computer could not be deleted: \(error)")
            }
        }
    }

    func wait() { queue.sync {} }
}
