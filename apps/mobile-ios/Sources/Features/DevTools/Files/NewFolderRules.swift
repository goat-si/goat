import Foundation

/// RN `lib/newFolder.ts`: what the New folder sheet accepts and what it says when the host refuses.
enum NewFolderRules {
    static var invalidName: String { GoatL10n.sourceText("Use a plain folder name: no “..”, control characters or reserved names.") }
    static var outsideWorkspace: String { GoatL10n.sourceText("The folder has to stay inside this workspace.") }
    static var fallback: String { GoatL10n.sourceText("The folder could not be created.") }

    /// RN `newFolderErrorMessage` (`newFolder.ts:5-42`).
    static func errorMessage(for error: any Error) -> String {
        guard let refusal = error as? GoatFolderRefusal else { return fallback }
        switch refusal.reason {
        case "already_exists": return GoatL10n.sourceText("A file or folder with this name already exists.")
        case "invalid_name": return invalidName
        case "workspace_path_outside_root", "resolved_path_outside_root": return outsideWorkspace
        case "permission_denied": return GoatL10n.sourceText("Permission denied creating the folder.")
        case "parent_missing": return GoatL10n.sourceText("The parent folder no longer exists.")
        case "protected_location": return GoatL10n.sourceText("Folders cannot be created in this location.")
        case "not_connected": return GoatL10n.sourceText("The environment is not connected.")
        case "unsupported", "bad_frame", "unknown_frame", "not_authorized": return GoatL10n.sourceText("This connection cannot make folders.")
        case "create_directory_failed": return fallback
        default:
            let message = refusal.message?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return message.isEmpty ? fallback : message
        }
    }

    /// RN `newFolderNameProblem` for the Files viewer's nested names (`newFolder.ts:50-60`); nil leaves it to the host.
    static func nameProblem(_ name: String) -> String? {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let first = trimmed.first, first == "/" || first == "\\" || first == "~" { return outsideWorkspace }
        let scalars = Array(trimmed)
        if scalars.count >= 2, scalars[0].isASCII, scalars[0].isLetter, scalars[1] == ":" { return outsideWorkspace }
        let segments = segmentsOf(trimmed)
        return segments.isEmpty || segments.contains("..") ? invalidName : nil
    }

    /// RN `newFolderNameReady` (`newFolder.ts:72-80`): Create waits for a name after the starting folder.
    static func nameReady(_ name: String, startPath: String) -> Bool {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        let start = segmentsOf(startPath)
        guard !start.isEmpty else { return true }
        return segmentsOf(name) != start
    }

    /// The path the host is asked for: the segments it reads (empty and `.` dropped, `newFolder.ts:63-69`).
    static func normalizedPath(_ name: String) -> String {
        segmentsOf(name).joined(separator: "/")
    }

    private static func segmentsOf(_ name: String) -> [String] {
        name.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(whereSeparator: { $0 == "/" || $0 == "\\" })
            .map(String.init)
            .filter { !$0.isEmpty && $0 != "." }
    }
}
