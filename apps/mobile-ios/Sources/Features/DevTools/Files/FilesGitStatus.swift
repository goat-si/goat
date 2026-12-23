import SwiftUI

/// How a file or folder of the tree differs from the last commit.
enum FilesGitMark: Equatable, Sendable {
    case added, modified, deleted, renamed, untracked
    /// A folder with a changed file in it.
    case containsChanges

    init?(status: String) {
        switch status {
        case "added": self = .added
        case "modified": self = .modified
        case "deleted": self = .deleted
        case "renamed": self = .renamed
        case "untracked": self = .untracked
        default: return nil
        }
    }

    /// Git's own letters, so the color is never the only sign.
    var letter: String {
        switch self {
        case .added: "A"
        case .modified: "M"
        case .deleted: "D"
        case .renamed: "R"
        case .untracked: "U"
        case .containsChanges: "•"
        }
    }

    func label(_ locale: Locale) -> String {
        switch self {
        case .added: FilesL10n.text("Added", ko: "추가됨", locale)
        case .modified: FilesL10n.text("Modified", ko: "수정됨", locale)
        case .deleted: FilesL10n.text("Deleted", ko: "삭제됨", locale)
        case .renamed: FilesL10n.text("Renamed", ko: "이름 변경됨", locale)
        case .untracked: FilesL10n.text("Untracked", ko: "추적 안 됨", locale)
        case .containsChanges: FilesL10n.text("Contains changes", ko: "변경 사항 있음", locale)
        }
    }

    func color(_ palette: GoatColorPalette) -> Color {
        switch self {
        case .added, .untracked: palette.diffAddForeground.color
        case .deleted: palette.diffRemoveForeground.color
        case .modified, .renamed: palette.warning.color
        case .containsChanges: palette.foregroundMuted.color
        }
    }
}

/// Git status of a workspace, by path.
struct FilesGitStatus: Equatable, Sendable {
    private var files: [String: FilesGitMark] = [:]
    private var changedFolders: Set<String> = []
    /// Git lists an untracked folder once, instead of its files.
    private var untrackedFolders: Set<String> = []

    init() {}

    init(_ entries: [WorkspaceGitStatusItem]) {
        for entry in entries {
            guard let mark = FilesGitMark(status: entry.status) else { continue }
            let isFolder = entry.path.hasSuffix("/")
            let path = isFolder ? String(entry.path.dropLast()) : entry.path
            if isFolder { untrackedFolders.insert(path) } else { files[path] = mark }
            for folder in Self.parents(of: path) { changedFolders.insert(folder) }
        }
    }

    func mark(for entry: FileTreeEntryItem) -> FilesGitMark? {
        if let mark = files[entry.path] { return mark }
        if !untrackedFolders.isEmpty, !entry.ignored,
           untrackedFolders.contains(entry.path) || Self.parents(of: entry.path).contains(where: untrackedFolders.contains) {
            return .untracked
        }
        return entry.kind == .directory && changedFolders.contains(entry.path) ? .containsChanges : nil
    }

    private static func parents(of path: String) -> [String] {
        var parents: [String] = []
        var rest = path[...]
        while let slash = rest.lastIndex(of: "/") {
            rest = rest[..<slash]
            parents.append(String(rest))
        }
        return parents
    }
}

extension FilesBrowserViewModel {
    /// Reads the marks again. Without an answer the last ones stay: they are a help, and the tree works without them.
    func loadGitStatus() async {
        guard let filesClient = client as? any GoatWorkspaceFilesClientProtocol,
              let status = try? await filesClient.workspaceGitStatus(scope: scope), !Task.isCancelled else { return }
        gitStatus = FilesGitStatus(status.entries)
    }
}
