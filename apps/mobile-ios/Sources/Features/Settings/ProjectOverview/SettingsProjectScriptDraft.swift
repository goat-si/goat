import Foundation

/// The add or edit form of one project action (web projectHelpers.ts ScriptDraft).
public struct SettingsProjectScriptDraft: Equatable, Sendable {
    public static let icons = ["play", "test", "lint", "configure", "build", "debug"]

    public var name = ""
    public var command = ""
    public var icon = "play"
    public var runOnWorktreeCreate = false
    public var waitForSetup = false
    public var runOnSettle = false
    public var stopOnSettle = false
    public var runAsCheck = false
    public var checkInSharedCheckout = false
    public var previewURL = ""
    public var autoOpenPreview = false

    public init() {}

    public init(script: SettingsProjectScriptRecord) {
        name = script.name
        command = script.command
        icon = script.icon
        runOnWorktreeCreate = script.runOnWorktreeCreate
        waitForSetup = script.runOnWorktreeCreate && script.runAsync == false
        runOnSettle = script.runOnSettle
        stopOnSettle = script.stopOnSettle
        runAsCheck = script.runAsCheck
        checkInSharedCheckout = script.runAsCheck && script.checkInSharedCheckout
        previewURL = script.previewURL ?? ""
        autoOpenPreview = script.previewURL != nil && script.autoOpenPreview
    }

    public var isComplete: Bool { name.trimmedNonEmpty != nil && command.trimmedNonEmpty != nil }

    /// This form with every field the person left alone taken from the action as the computer has it now.
    func merged(openedAs original: Self, onto current: Self) -> Self {
        var out = self
        func keep<Value: Equatable>(_ field: WritableKeyPath<Self, Value>) {
            if self[keyPath: field] == original[keyPath: field] { out[keyPath: field] = current[keyPath: field] }
        }
        for text in [\Self.name, \.command, \.icon, \.previewURL] { keep(text) }
        for flag in [
            \Self.runOnWorktreeCreate, \.waitForSetup, \.runOnSettle, \.stopOnSettle, \.runAsCheck, \.checkInSharedCheckout, \.autoOpenPreview,
        ] { keep(flag) }
        return out
    }

    /// Saves the form into the action, keeping what the form does not show.
    func applied(to script: SettingsProjectScriptRecord) -> SettingsProjectScriptRecord {
        var out = script
        out.name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        out.command = command.trimmingCharacters(in: .whitespacesAndNewlines)
        out.icon = icon
        out.runOnWorktreeCreate = runOnWorktreeCreate
        if !runOnWorktreeCreate { out.runAsync = nil }
        else if waitForSetup { out.runAsync = false }
        else if out.runAsync == false { out.runAsync = nil }
        out.runOnSettle = runOnSettle
        out.stopOnSettle = stopOnSettle
        out.runAsCheck = runAsCheck
        out.checkInSharedCheckout = runAsCheck && checkInSharedCheckout
        out.previewURL = previewURL.trimmedNonEmpty
        out.autoOpenPreview = out.previewURL != nil && autoOpenPreview
        return out
    }
}

public enum SettingsProjectScriptEdits {
    private static let maxIDLength = 24

    /// 1 to 24 lowercase letters, digits or hyphens, a letter or digit first (host commands.rs is_valid_script_id).
    public static func nextID(name: String, taken: Set<String>) -> String {
        func cut(_ text: Substring, _ length: Int) -> String {
            var out = text.prefix(length)
            while out.last == "-" { out.removeLast() }
            return String(out)
        }
        let words = name.lowercased().split { !($0.isASCII && ($0.isLetter || $0.isNumber)) }
        let cleaned = cut(Substring(words.joined(separator: "-")), maxIDLength)
        let base = cleaned.isEmpty ? "script" : cleaned
        guard taken.contains(base) else { return base }
        var number = 2
        while true {
            let suffix = "-\(number)"
            let candidate = cut(Substring(base), maxIDLength - suffix.count) + suffix
            if !taken.contains(candidate) { return candidate }
            number += 1
        }
    }

    /// The list with the draft saved into it, or nil when the edited action is gone. One action at most sets up worktrees,
    /// one runs on settle and one is the check, so the saved action takes the role from the one that had it
    /// (web projectHelpers.ts releaseClaimedRoles).
    public static func upsert(
        _ draft: SettingsProjectScriptDraft, editingID: String?, original: SettingsProjectScriptDraft? = nil,
        into scripts: [SettingsProjectScriptRecord], takenIDs: Set<String>
    ) -> [SettingsProjectScriptRecord]? {
        var next = scripts
        let index: Int
        if let editingID {
            guard let found = scripts.firstIndex(where: { $0.id == editingID }) else { return nil }
            index = found
        } else {
            let id = nextID(name: draft.name, taken: takenIDs.union(scripts.map(\.id)))
            next.append(SettingsProjectScriptRecord(id: id, name: "", command: ""))
            index = next.count - 1
        }
        let form = original.map { draft.merged(openedAs: $0, onto: SettingsProjectScriptDraft(script: next[index])) } ?? draft
        let saved = form.applied(to: next[index])
        next[index] = saved
        for other in next.indices where other != index {
            if saved.runOnWorktreeCreate, next[other].runOnWorktreeCreate {
                next[other].runOnWorktreeCreate = false
                next[other].runAsync = nil
            }
            if saved.runOnSettle { next[other].runOnSettle = false }
            if saved.runAsCheck {
                next[other].runAsCheck = false
                next[other].checkInSharedCheckout = false
            }
        }
        return next
    }

    /// The action that loses a role when the draft is saved.
    static func owner(
        of role: KeyPath<SettingsProjectScriptRecord, Bool>, besides editingID: String?, in scripts: [SettingsProjectScriptRecord]
    ) -> SettingsProjectScriptRecord? {
        scripts.first { $0.id != editingID && $0[keyPath: role] }
    }
}
