import Foundation

/// The file a link means when an agent shortened its path to a name or to its last folders.
/// Port of `pickWorkspaceLinkMatch` (packages/goat2-client/src/shared/workspaceBasenameLookup.ts), for one file only.
enum ThreadFileLinkLookup {
    static let limit = 25

    /// What to search for, or nil when the link names its file exactly.
    static func query(_ path: String, root: String) -> String? {
        guard !root.isEmpty, let relative = relative(path, root: root), !relative.isEmpty, !relative.hasSuffix("/"),
              relative.range(of: #"^(?:/|~/|\.{1,2}/|[A-Za-z]:[\\/]|\\\\)"#, options: .regularExpression) == nil else { return nil }
        return withoutRepeatedRoot(relative, root: root) ?? relative
    }

    /// The one file of the folder that fits. Nil when none does, or when more than one does.
    static func match(_ path: String, root: String, files: [String]) -> String? {
        guard let relative = relative(path, root: root) else { return nil }
        if files.contains(relative) { return relative }
        if let direct = withoutRepeatedRoot(relative, root: root), files.contains(direct) { return direct }
        let fits = Set(files.filter { $0.hasSuffix("/" + relative) })
        if !fits.isEmpty { return fits.count == 1 ? fits.first : nil }
        guard !relative.contains("/") else { return nil }
        let folded = Set(files.filter { ($0 as NSString).lastPathComponent.lowercased() == relative.lowercased() })
        return folded.count == 1 ? folded.first : nil
    }

    /// The path below the project folder. Another absolute path names its file already.
    private static func relative(_ path: String, root: String) -> String? {
        guard path.hasPrefix("/") else { return path }
        let folder = root.hasSuffix("/") ? root : root + "/"
        return path.hasPrefix(folder) ? String(path.dropFirst(folder.count)) : nil
    }

    /// A path from the repository's root repeats the folder of a project inside it: `apps/web/src/a.ts` in `…/apps/web`.
    private static func withoutRepeatedRoot(_ path: String, root: String) -> String? {
        let parts = path.split(separator: "/"), folders = root.split(separator: "/")
        for count in stride(from: min(folders.count, parts.count - 1), to: 0, by: -1) where folders.suffix(count) == parts.prefix(count) {
            return parts.dropFirst(count).joined(separator: "/")
        }
        return nil
    }
}

/// Opens file links of one thread. The newest tap wins when searches overlap.
@MainActor
final class ThreadFileLinkOpener {
    private static var taps = 0
    /// A slow link opens the file as written.
    static let patience: Duration = .seconds(3)

    static func open(
        _ path: String, root: String?, search: @escaping @Sendable (String) async throws -> [FileSearchMatchItem],
        show: @escaping @MainActor (String) -> Void
    ) {
        taps += 1
        guard let root, let query = ThreadFileLinkLookup.query(path, root: root) else { return show(path) }
        let tap = taps
        Task {
            let found = Task { ((try? await search(query)) ?? []).filter { $0.kind != .directory }.map(\.path) }
            let arrived = await ThreadRefreshRace.finishes(within: patience) { _ = await found.value }
            guard tap == taps else { return }
            show(arrived ? ThreadFileLinkLookup.match(path, root: root, files: await found.value) ?? path : path)
        }
    }
}
