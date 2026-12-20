import Foundation

/// RN `mediaFileReference` (`packages/goat2-client/runtime/mediaReference.ts:5-58`) and `resolveWorkspaceFilePath`
/// (`apps/mobile/src/features/files/filePath.ts:38-48`): the media actions' full path, and a relative path only when
/// that path lies inside the workspace root (so Copy relative path is offered only then).
enum FileMediaReference {
    struct Reference: Equatable {
        let path: String
        let relativePath: String?
    }

    /// The file's path on the host: an absolute path as given, else joined to the workspace root with its separator.
    static func resolvedPath(_ path: String, workspaceRoot: String?) -> String {
        guard let root = workspaceRoot, !root.isEmpty, !isAbsolute(path) else { return path }
        let separator = isWindowsStyle(root) ? "\\" : "/"
        let trimmedRoot = root.hasSuffix("/") || root.hasSuffix("\\") ? String(root.dropLast()) : root
        return trimmedRoot + separator + path
    }

    static func reference(path: String, workspaceRoot: String?) -> Reference {
        guard let target = parts(path), let root = workspaceRoot, let workspace = parts(root),
              target.windows == workspace.windows, target.root == workspace.root,
              target.segments.count > workspace.segments.count,
              workspace.segments.enumerated().allSatisfy({ index, segment in
                  workspace.windows
                      ? segment.lowercased() == target.segments[index].lowercased()
                      : segment == target.segments[index]
              })
        else { return Reference(path: path, relativePath: nil) }
        return Reference(path: path, relativePath: target.segments.dropFirst(workspace.segments.count).joined(separator: "/"))
    }

    private struct Parts {
        let root: String
        let segments: [String]
        let windows: Bool
    }

    private static func isWindowsAbsolute(_ path: String) -> Bool {
        let chars = Array(path)
        return chars.count >= 3 && chars[0].isLetter && chars[1] == ":" && (chars[2] == "\\" || chars[2] == "/")
    }

    private static func isWindowsStyle(_ path: String) -> Bool {
        isWindowsAbsolute(path) || path.hasPrefix("\\\\") || (path.contains("\\") && !path.contains("/"))
    }

    private static func isAbsolute(_ path: String) -> Bool {
        path.hasPrefix("/") || isWindowsAbsolute(path) || path.hasPrefix("\\\\")
    }

    /// RN `absolutePathParts`: drive or UNC root (lowercased on Windows) and the normalised segments.
    private static func parts(_ path: String) -> Parts? {
        let windows = isWindowsAbsolute(path) || path.hasPrefix("//") || path.hasPrefix("\\\\")
        let normalized = windows ? path.replacingOccurrences(of: "\\", with: "/") : path
        let prefix: String
        if windows {
            guard let match = normalized.range(of: #"^(?:[A-Za-z]:/|//[^/]+/[^/]+(?:/|$))"#, options: .regularExpression)
            else { return nil }
            prefix = String(normalized[match])
        } else if normalized.hasPrefix("/") {
            prefix = "/"
        } else {
            return nil
        }
        var segments: [String] = []
        for segment in normalized.dropFirst(prefix.count).split(separator: "/", omittingEmptySubsequences: false) {
            if segment.isEmpty || segment == "." { continue }
            if segment == ".." { if !segments.isEmpty { segments.removeLast() } } else { segments.append(String(segment)) }
        }
        let root = prefix.hasSuffix("/") ? String(prefix.dropLast()) : prefix
        return Parts(root: windows ? root.lowercased() : root, segments: segments, windows: windows)
    }
}
