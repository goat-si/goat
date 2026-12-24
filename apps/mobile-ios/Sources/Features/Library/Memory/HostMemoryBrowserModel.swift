import Foundation
import Observation

/// State of RN `HostMemoryBrowser` (`features/library/HostMemoryBrowser.tsx:130-268`): the memory listing,
/// the open folder and the read-only file reader, with request sequencing so a late answer never
/// replaces a newer one.
@Observable
@MainActor
public final class HostMemoryBrowserModel {
    public enum ListState: Sendable, Equatable {
        case loading
        case error(message: String)
        case ready(available: Bool, status: HostMemoryStatusSnapshot?, files: [HostMemoryFileEntry])
    }

    public enum ReaderState: Sendable, Equatable {
        case idle
        case loading(path: String, title: String?)
        case error(path: String, title: String?, message: String)
        case ready(document: HostMemoryFileDocument, title: String?)
    }

    public let machineID: String
    public let machineLabel: String
    public private(set) var listState: ListState = .loading
    public private(set) var reader: ReaderState = .idle
    public var activeFolder: String?
    /// The memory folder the host reported last; kept while it is away.
    public private(set) var rootPath: String?
    private let client: any GoatLibraryClientProtocol
    private var requestGeneration: UInt64 = 0
    private var readGeneration: UInt64 = 0
    /// Bumped by every connection change, like RN's effect cleanup (`active = false`): an older
    /// reconnect that finishes late never touches the reader.
    private var connectionGeneration: UInt64 = 0
    private var connected = false
    private var supported = true

    public init(client: any GoatLibraryClientProtocol, machineID: String, machineLabel: String) {
        self.client = client
        self.machineID = machineID
        self.machineLabel = machineLabel
    }

    private var readerPath: String? {
        switch reader {
        case .idle: return nil
        case .loading(let path, _), .error(let path, _, _): return path
        case .ready(let document, _): return document.path
        }
    }

    /// RN `load` (`HostMemoryBrowser.tsx:151-178`). Returns the listed files when the host offers memory.
    @discardableResult
    public func load() async -> [HostMemoryFileEntry]? {
        guard connected, supported else { return nil }
        requestGeneration &+= 1
        let generation = requestGeneration
        listState = .loading
        do {
            let snapshot = try await client.loadHostMemorySnapshot(machineID: machineID)
            guard generation == requestGeneration else { return nil }
            if let root = snapshot.status?.rootPath { rootPath = root }
            listState = .ready(available: snapshot.available, status: snapshot.status, files: snapshot.files)
            return snapshot.available ? snapshot.files : []
        } catch is CancellationError {
            return nil
        } catch {
            guard generation == requestGeneration else { return nil }
            listState = .error(message: Self.failureMessage(error, fallback: GoatL10n.sourceText("Could not load memory files.")))
            return nil
        }
    }

    /// RN connection effect (`HostMemoryBrowser.tsx:207-231`): offline or unsupported keeps the reader's
    /// place without reading; online lists again and reopens the same file only if it is still listed.
    public func connectionChanged(connected: Bool, supported: Bool) async {
        connectionGeneration &+= 1
        let generation = connectionGeneration
        self.connected = connected
        self.supported = supported
        let resume = readerPath
        guard connected, supported else {
            requestGeneration &+= 1
            readGeneration &+= 1
            reader = resume.map { .loading(path: $0, title: nil) } ?? .idle
            listState = .ready(available: false, status: nil, files: [])
            return
        }
        let files = await load()
        guard generation == connectionGeneration, !Task.isCancelled, let resume, resume == readerPath else { return }
        if files?.contains(where: { $0.path == resume }) == true {
            await openFile(path: resume, title: nil)
        } else {
            reader = .idle
        }
    }

    /// RN `openFile` (`HostMemoryBrowser.tsx:180-205`).
    public func openFile(path: String, title: String?) async {
        readGeneration &+= 1
        let generation = readGeneration
        reader = .loading(path: path, title: title)
        do {
            let document = try await client.readHostMemoryFile(machineID: machineID, path: path)
            guard generation == readGeneration else { return }
            reader = .ready(document: document, title: title)
        } catch is CancellationError {
            return
        } catch {
            guard generation == readGeneration else { return }
            reader = .error(path: path, title: title, message: Self.failureMessage(error, fallback: GoatL10n.sourceText("Could not open memory file.")))
        }
    }

    public func closeReader() {
        readGeneration &+= 1
        reader = .idle
    }

    /// The folder back header shows only while a folder is open and no search runs (`HostMemoryBrowser.tsx:239`).
    public func canGoBackToFolderList(searchQuery: String) -> Bool {
        activeFolder != nil && searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func rows(searchQuery: String) -> [HostMemoryRow] {
        guard case .ready(_, _, let files) = listState else { return [] }
        return HostMemoryListing.rows(for: files, activeFolder: activeFolder, searchQuery: searchQuery)
    }

    /// RN `extractFailureMessage`: local errors use their own words, a host error its message.
    nonisolated static func failureMessage(_ error: any Error, fallback: String) -> String {
        if let local = error as? HostMemoryLocalError { return local.errorDescription ?? fallback }
        let message = ((error as? any LocalizedError)?.errorDescription ?? error.localizedDescription)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return message.isEmpty ? fallback : message
    }

    // MARK: - Copy

    /// "1 memory file" / "{count} memory files" (`HostMemoryBrowser.tsx:551-553`).
    public nonisolated static func fileCountLabel(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("1 memory file") : GoatL10n.sourceText("\(count) memory files")
    }

    public nonisolated static func conflictLabel(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("1 conflict") : GoatL10n.sourceText("\(count) conflicts")
    }

    public nonisolated static func folderFileCountLabel(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("1 file") : GoatL10n.sourceText("\(count) files")
    }
}
