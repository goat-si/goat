import CryptoKit
import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Text typed into a note that was not saved, with the version it started from.
struct NoteTypingRecord: Codable, Equatable, Sendable {
    let environmentID: String
    let path: String
    let title: String
    let body: String
    let status: String
    /// What the hub or this phone's saved draft held when the typing began.
    let savedBody: String
    let savedStatus: String
    let revision: String?

    var key: NoteDeliveryKey { NoteDeliveryKey(environmentID: environmentID, path: path) }

    var holdsSecret: Bool { ComposerSecretScanner.containsSecret(body) || ComposerSecretScanner.containsSecret(savedBody) }
}

/// Unsaved typing outlives the note's screen and the app, and comes back when the note is opened again. It is never sent: only
/// Save puts it into the outbox. Works like `FileDraftStore`: text with keys in it stays in memory only.
@MainActor
final class NoteTypingStore {
    static let shared = NoteTypingStore(folder: defaultFolder)

    private var records: [NoteDeliveryKey: NoteTypingRecord] = [:]
    /// Notes whose file was read, so opening a note reads it once.
    private var read: Set<NoteDeliveryKey> = []
    private var unwritten: Set<NoteDeliveryKey> = []
    var isWaitingToWrite: Bool { !unwritten.isEmpty }
    private(set) var writing: Task<Void, Never>?
    private let disk: NoteTypingDisk
    private let delay: Duration
    private nonisolated(unsafe) var observers: [any NSObjectProtocol] = []

    init(folder: URL, delay: Duration = .milliseconds(400)) {
        disk = NoteTypingDisk(folder: folder)
        self.delay = delay
        #if canImport(UIKit)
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
            return FileManager.default.temporaryDirectory.appendingPathComponent("goat-note-typing-\(UUID().uuidString)", isDirectory: true)
        }
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        return support.appendingPathComponent("goat-note-typing", isDirectory: true)
    }

    func record(for key: NoteDeliveryKey) -> NoteTypingRecord? {
        guard records[key] == nil, !read.contains(key) else { return records[key] }
        do {
            records[key] = try disk.record(for: key)
            read.insert(key)
        } catch {
            // A phone that was not unlocked yet cannot read its files, so this is tried again.
            GoatCoreLog.warning("Unsaved note text could not be read back: \(type(of: error))")
        }
        return records[key]
    }

    func keep(_ record: NoteTypingRecord) {
        guard records[record.key] != record else { return }
        records[record.key] = record
        read.insert(record.key)
        unwritten.insert(record.key)
        guard writing == nil else { return }
        // Once for many keys, but never put off by further typing.
        writing = Task { [weak self, delay] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.write()
        }
    }

    /// The text was saved or thrown away.
    func remove(_ key: NoteDeliveryKey) {
        records[key] = nil
        read.insert(key)
        unwritten.remove(key)
        disk.remove(key)
    }

    /// The computer was removed from this phone.
    func removeAll(environmentID: String) {
        records = records.filter { $0.key.environmentID != environmentID }
        unwritten = unwritten.filter { $0.environmentID != environmentID }
        disk.removeAll(environmentID: environmentID)
    }

    /// Everything typed so far is on disk when this returns.
    func flush() {
        write()
        disk.wait()
    }

    /// Writes this note now. Throws when its text could not be stored.
    func store(_ key: NoteDeliveryKey) throws {
        guard let record = records[key] else { return }
        try disk.writeNow(record)
        unwritten.remove(key)
    }

    private func write() {
        writing?.cancel()
        writing = nil
        for key in unwritten {
            guard let record = records[key] else { continue }
            disk.write(record) { [weak self] in
                // Written with the next change, or when the app goes to the background.
                Task { @MainActor in self?.writeAgain(key) }
            }
        }
        unwritten = []
    }

    private func writeAgain(_ key: NoteDeliveryKey) {
        if records[key] != nil { unwritten.insert(key) }
    }
}

/// One folder for each computer with one file for each note. Everything happens in order on one queue, away from typing.
private final class NoteTypingDisk: Sendable {
    private let folder: URL
    private let queue = DispatchQueue(label: "goat.note-typing", qos: .userInitiated)

    init(folder: URL) { self.folder = folder }

    private func folder(ofComputer id: String) -> URL { folder.appendingPathComponent(Self.hash(id), isDirectory: true) }

    private func file(of key: NoteDeliveryKey) -> URL {
        folder(ofComputer: key.environmentID).appendingPathComponent(Self.hash(key.path) + ".json")
    }

    private static func hash(_ text: String) -> String { SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined() }

    func record(for key: NoteDeliveryKey) throws -> NoteTypingRecord? {
        try queue.sync {
            let file = file(of: key)
            guard FileManager.default.fileExists(atPath: file.path) else { return nil }
            let record = try JSONDecoder().decode(NoteTypingRecord.self, from: Data(contentsOf: file))
            return record.key == key ? record : nil
        }
    }

    func write(_ record: NoteTypingRecord, onFailure: @escaping @Sendable () -> Void) {
        queue.async { [self] in
            do { try put(record) } catch {
                GoatCoreLog.warning("Unsaved note text could not be stored: \(type(of: error))")
                onFailure()
            }
        }
    }

    func writeNow(_ record: NoteTypingRecord) throws { try queue.sync { try put(record) } }

    private func put(_ record: NoteTypingRecord) throws {
        let file = file(of: record.key)
        guard !record.holdsSecret else { return delete(file) }
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        var folder = folder, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        var options: Data.WritingOptions = [.atomic]
        #if os(iOS)
        // The app may be asked to write while the phone is locked.
        options.insert(.completeFileProtectionUntilFirstUserAuthentication)
        #endif
        try JSONEncoder().encode(record).write(to: file, options: options)
    }

    func remove(_ key: NoteDeliveryKey) {
        queue.async { [self] in delete(file(of: key)) }
    }

    func removeAll(environmentID: String) {
        queue.sync { delete(folder(ofComputer: environmentID)) }
    }

    private func delete(_ url: URL) {
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        do { try FileManager.default.removeItem(at: url) } catch {
            GoatCoreLog.warning("Note text that is no longer needed could not be deleted: \(type(of: error))")
        }
    }

    func wait() { queue.sync {} }
}

// MARK: - The note that is being edited

extension NoteDetailViewModel {
    /// Keeps the editor's text while it is not saved, and drops the copy once it is saved or thrown away.
    func typingDidChange() {
        guard let typing, followsTyping else { return }
        if shouldPreventLeave {
            holdsTyping = true
            typing.keep(typingRecord)
        } else if holdsTyping {
            holdsTyping = false
            typing.remove(deliveryKey)
        }
    }

    /// Asked before the note leaves the screen for another page. False keeps it there, with the reason above the text: what was
    /// typed could not be stored.
    func storeTypingBeforeLeaving() -> Bool {
        guard shouldPreventLeave else { return true }
        guard let typing else { return false }
        do {
            // The store has every change already. When the same note was saved on another page since then, there is nothing left
            // to keep, and this older text must not come back.
            try typing.store(deliveryKey)
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }
}
