import Foundation

/// Host memory status, as the paired host reports it (RN `hostMemoryClient.ts:15-23`).
public struct HostMemoryStatusSnapshot: Sendable, Equatable {
    public let syncEnabled: Bool
    public let fileCount: Int
    public let conflictCount: Int
    /// The memory folder on that computer; nil when the host does not name it.
    public let rootPath: String?

    public init(syncEnabled: Bool, fileCount: Int, conflictCount: Int, rootPath: String? = nil) {
        self.syncEnabled = syncEnabled
        self.fileCount = fileCount
        self.conflictCount = conflictCount
        self.rootPath = rootPath
    }
}

extension HostMemoryStatusSnapshot {
    init(_ status: GoatCoreMemoryStatus) {
        let root = status.memoryRootPath?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.init(syncEnabled: status.syncEnabled, fileCount: status.fileCount, conflictCount: status.conflictCount,
                  rootPath: root.isEmpty ? nil : root)
    }
}

/// The memory cards' text about the folder.
enum HostMemoryCopy {
    /// What the app names while a computer has not reported its folder.
    static let defaultRoot = "~/.goat2/memory"

    static func offline(root: String?, locale: Locale? = nil) -> String {
        naming(root, in: GoatL10n.sourceText("Memory files in ~/.goat2/memory become available once this machine reconnects.", locale: locale))
    }

    static func empty(machine: String, root: String?, locale: Locale? = nil) -> String {
        naming(root, in: GoatL10n.sourceText("Memories saved on \(machine) in ~/.goat2/memory will appear here.", locale: locale))
    }

    /// Every translation spells the default folder the same way, so the reported one takes its place.
    private static func naming(_ root: String?, in text: String) -> String {
        root.map { text.replacingOccurrences(of: defaultRoot, with: $0) } ?? text
    }
}

/// One file under the host's memory folder (RN `hostMemoryClient.ts:25-41`).
public struct HostMemoryFileEntry: Sendable, Equatable, Hashable {
    public let path: String
    public let bytes: Int
    public let hasConflict: Bool
    public let provenance: String?
    /// Human label from the host (page title, thread title, bot name); nil when only the path is known.
    public let title: String?
    /// Short context under the title (e.g. "Routine · Ops bot").
    public let subtitle: String?
    /// First fact of the page, clipped.
    public let summary: String?

    public init(
        path: String,
        bytes: Int,
        hasConflict: Bool = false,
        provenance: String? = nil,
        title: String? = nil,
        subtitle: String? = nil,
        summary: String? = nil
    ) {
        self.path = path
        self.bytes = bytes
        self.hasConflict = hasConflict
        self.provenance = provenance
        self.title = title
        self.subtitle = subtitle
        self.summary = summary
    }
}

/// A memory file read from the host (RN `hostMemoryClient.ts:43-53`).
public struct HostMemoryFileDocument: Sendable, Equatable {
    public let path: String
    public let content: String
    public let bytes: Int

    public init(path: String, content: String, bytes: Int) {
        self.path = path
        self.content = content
        self.bytes = bytes
    }
}

/// Result of listing host memory. `available == false` is RN's "this host does not offer memory browsing"
/// answer (capability or method missing, or a denial), which is not an error (RN `hostMemoryClient.ts:136-199`).
public struct HostMemorySnapshot: Sendable, Equatable {
    public let status: HostMemoryStatusSnapshot?
    public let files: [HostMemoryFileEntry]
    public let available: Bool

    public init(status: HostMemoryStatusSnapshot?, files: [HostMemoryFileEntry], available: Bool) {
        self.status = status
        self.files = files
        self.available = available
    }

    public static let unavailable = HostMemorySnapshot(status: nil, files: [], available: false)
}

/// Local failures with RN's own words (RN `HostMemoryBrowser.tsx:100-113`).
public enum HostMemoryLocalError: Error, Sendable, Equatable, LocalizedError {
    case notConnected
    case loadFailed
    case readUnavailable
    case readFailed
    case notFound

    public var errorDescription: String? {
        switch self {
        case .notConnected: return GoatL10n.sourceText("Machine is not connected.")
        case .loadFailed: return GoatL10n.sourceText("Could not load host memory.")
        case .readUnavailable: return GoatL10n.sourceText("Reading host memory files is unavailable on this connection.")
        case .readFailed: return GoatL10n.sourceText("Could not read memory file.")
        case .notFound: return GoatL10n.sourceText("Memory file was not found.")
        }
    }
}

/// A row of the memory list: a top-level folder or a file (RN `hostMemoryClient.ts:232-248`).
public enum HostMemoryRow: Sendable, Equatable, Identifiable {
    case folder(name: String, fileCount: Int, hasConflict: Bool)
    /// `displayName` is the host title when there is one, else the file name. `secondaryLabel` is the
    /// file name (and subtitle) under a titled row, nil when the row already shows the file name.
    case file(entry: HostMemoryFileEntry, displayName: String, secondaryLabel: String?)

    public var id: String {
        switch self {
        case .folder(let name, _, _): return "folder:" + name
        case .file(let entry, _, _): return "file:" + entry.path
        }
    }

    var sortName: String {
        switch self {
        case .folder(let name, _, _): return name
        case .file(_, let displayName, _): return displayName
        }
    }
}

public enum HostMemoryListing {
    static func fileRow(_ entry: HostMemoryFileEntry, fileName: String) -> HostMemoryRow {
        let title = entry.title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let subtitle = entry.subtitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !title.isEmpty else {
            return .file(entry: entry, displayName: fileName, secondaryLabel: nil)
        }
        let secondary = !subtitle.isEmpty && subtitle != title && !fileName.contains(subtitle)
            ? "\(fileName) · \(subtitle)"
            : fileName
        return .file(entry: entry, displayName: title, secondaryLabel: secondary)
    }

    private static func ascending(_ lhs: String, _ rhs: String) -> Bool {
        lhs.localizedCompare(rhs) == .orderedAscending
    }

    /// Folder / file grouping and search of the memory list (RN `hostMemoryClient.ts:261-318`).
    /// A search lists every matching file by full path, an open folder lists its files, and otherwise
    /// top-level folders come first, then root files.
    public static func rows(
        for entries: [HostMemoryFileEntry],
        activeFolder: String?,
        searchQuery: String
    ) -> [HostMemoryRow] {
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !query.isEmpty {
            return entries
                .filter { entry in
                    entry.path.lowercased().contains(query)
                        || (entry.title?.lowercased().contains(query) ?? false)
                        || (entry.summary?.lowercased().contains(query) ?? false)
                        || (entry.provenance?.lowercased().contains(query) ?? false)
                }
                .sorted { ascending($0.path, $1.path) }
                .map { fileRow($0, fileName: $0.path) }
        }

        if let activeFolder {
            let prefix = activeFolder + "/"
            return entries
                .filter { $0.path.hasPrefix(prefix) }
                .sorted { ascending($0.path, $1.path) }
                .map { fileRow($0, fileName: String($0.path.dropFirst(prefix.count))) }
        }

        var folders: [String: (count: Int, conflict: Bool)] = [:]
        var rootFiles: [HostMemoryRow] = []
        for entry in entries {
            if let slash = entry.path.firstIndex(of: "/"), slash > entry.path.startIndex {
                let folder = String(entry.path[..<slash])
                let existing = folders[folder] ?? (0, false)
                folders[folder] = (existing.count + 1, existing.conflict || entry.hasConflict)
            } else {
                rootFiles.append(fileRow(entry, fileName: entry.path))
            }
        }
        let folderRows = folders.keys
            .sorted(by: ascending)
            .map { name -> HostMemoryRow in
                let info = folders[name] ?? (0, false)
                return .folder(name: name, fileCount: info.count, hasConflict: info.conflict)
            }
        return folderRows + rootFiles.sorted { ascending($0.sortName, $1.sortName) }
    }

    /// RN `formatMemoryBytes` (`hostMemoryClient.ts:320-325`): "512 B", "1.5 KB", "2.0 MB".
    public static func formatBytes(_ bytes: Int) -> String {
        guard bytes >= 0 else { return "0 B" }
        if bytes < 1024 { return "\(bytes) B" }
        if bytes < 1024 * 1024 { return String(format: "%.1f KB", Double(bytes) / 1024) }
        return String(format: "%.1f MB", Double(bytes) / (1024 * 1024))
    }
}
