import Foundation

/// The path and first text of a new memory page (web MemoryFileTree.tsx buildNewPagePath, memoryViewModel.ts buildNewPageTemplate).
public enum SettingsMemoryNewPage {
    public enum Folder: String, CaseIterable, Identifiable, Sendable {
        case projects, machines, companies, people, concepts, sites, agent, bots, entities, work, playbooks, tasks
        public var id: String { rawValue }
    }

    static let userFile = "USER.md"
    private static let maxSlugBytes = 120

    /// The page's path, or nil for a name the host would refuse (goat2_memory paths::validate_slug): letters, digits, "-", "_"
    /// and ".", at most 120 bytes, never a Windows device name.
    public static func path(folder: Folder, name: String) -> String? {
        let kept = bare(name).precomposedStringWithCanonicalMapping.lowercased().map { character -> Character in
            character.isLetter || character.isNumber || "_.".contains(character) ? character : "-"
        }
        let slug = String(kept).split(separator: "-")
            .map { $0.split(separator: ".").joined(separator: ".") }
            .filter { !$0.isEmpty }
            .joined(separator: "-")
        let stem = slug.prefix { $0 != "." }
        guard !slug.isEmpty, slug.utf8.count <= maxSlugBytes,
              stem.range(of: "^(con|prn|aux|nul|com[0-9]|lpt[0-9])$", options: .regularExpression) == nil else { return nil }
        return folder == .bots ? "bots/\(slug)/MEMORY.md" : "\(folder.rawValue)/\(slug).md"
    }

    /// The name as a page heading.
    static func title(name: String) -> String {
        bare(name).split { $0.isWhitespace || "-_/".contains($0) }.joined(separator: " ")
    }

    private static func bare(_ name: String) -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.lowercased().hasSuffix(".md") ? String(trimmed.dropLast(3)) : trimmed
    }

    private static func kind(path: String) -> String {
        switch path.split(separator: "/").first.map(String.init) {
        case "projects": "project"
        case "machines": "machine"
        case "companies": "company"
        case "people": "people"
        case "sites": "site"
        case "agent": "agent"
        case "bots": "bot"
        default: "concept"
        }
    }

    public static func template(path: String, title: String, now: Date) -> String {
        let updated = now.formatted(.iso8601)
        return """
        ---
        kind: \(kind(path: path))
        title: \(title)
        updated: \(updated)
        provenance: user
        ---

        # \(title)

        ## Current

        ## History
        - [\(updated.prefix(10))] Page created.

        """
    }
}

public extension SettingsMemoryV2ViewModel {
    var canCreatePages: Bool {
        online && snapshot != nil && actions.onReadFileText != nil && actions.onSaveFileText != nil
    }

    var showsCreateUserFile: Bool { canCreatePages && !hasFile(SettingsMemoryNewPage.userFile) }

    /// Macs and Windows do not tell names apart by case, so a page that differs only there counts as the same one.
    func hasFile(_ path: String) -> Bool { visibleFiles.contains { $0.path.caseInsensitiveCompare(path) == .orderedSame } }

    func beginCreatingUserFile(now: Date = Date()) {
        guard showsCreateUserFile else { return }
        create(path: SettingsMemoryNewPage.userFile, title: SettingsMemoryNewPageL10n.userPreferences, now: now)
    }

    @discardableResult
    func beginCreatingPage(folder: SettingsMemoryNewPage.Folder, name: String, now: Date = Date()) -> Bool {
        guard canCreatePages, let path = SettingsMemoryNewPage.path(folder: folder, name: name), !hasFile(path) else { return false }
        create(path: path, title: SettingsMemoryNewPage.title(name: name), now: now)
        return true
    }

    /// Opens the editor on the template. The empty base revision tells the host that no file is expected there, so a page
    /// someone else made in the meantime comes back as a conflict.
    private func create(path: String, title: String, now: Date) {
        guard let save = actions.onSaveFileText else { return }
        let kind = SettingsMemoryFileLimits.l1Files.contains(path) ? "l1" : path.hasPrefix("bots/") ? "bot" : "page"
        fileEditor = SettingsMemoryFileEditorModel(
            path: path, template: SettingsMemoryNewPage.template(path: path, title: title, now: now),
            load: { _ in SettingsMemoryFileText(kind: kind, content: "", revision: "") },
            save: { [weak self] path, content, base, allowShrink in
                let outcome = try await save(path, content, base, allowShrink)
                if outcome == .saved { self?.showSavedFile(path: path) }
                return outcome
            }
        )
    }
}
