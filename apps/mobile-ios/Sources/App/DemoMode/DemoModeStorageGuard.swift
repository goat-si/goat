import Foundation

/// Puts the app's own storage back the way it was before Demo Mode.
///
/// The demo shows the real screens, and those save drafts, pins, filters and preferences where they always do. `begin`
/// copies what is there to a session folder, and `end` puts the copy back and deletes everything the demo added. The
/// session folder stays until `end` has finished, so a demo that the system ended is undone at the next launch. `end` moves the
/// copy back, which needs no free space, and can be repeated from any point where it stopped.
///
/// The conversation database (`goat-conversation-cache`) is left out: the real client keeps it open, and the demo client
/// never writes to it. Nothing here reads or writes the Keychain.
struct DemoModeStorageGuard: @unchecked Sendable {
    /// What screens write below Application Support, from the stores' own default locations.
    static let guardedPaths = [
        "composer-drafts", "new-task-drafts", "goat-bot-outbox", "goat-file-drafts", "goat-note-typing", "goat-work-locally.json",
    ]
    private static let defaultsFile = "defaults.plist"
    /// Written last, with the paths that were there. A copy without it is incomplete and must not replace anything.
    private static let readyFile = "ready"

    enum Failure: Error { case openSession }

    let defaults: UserDefaults
    let domain: String
    let support: URL
    let session: URL

    init(defaults: UserDefaults, domain: String, support: URL) {
        self.defaults = defaults
        self.domain = domain
        self.support = support
        session = support.appendingPathComponent("goat-demo-session", isDirectory: true)
    }

    static func live(bundle: Bundle = .main) -> DemoModeStorageGuard? {
        guard let domain = bundle.bundleIdentifier,
              let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else { return nil }
        return DemoModeStorageGuard(defaults: .standard, domain: domain, support: support)
    }

    private var files: FileManager { .default }
    private func copyURL(_ path: String) -> URL { session.appendingPathComponent("files", isDirectory: true).appendingPathComponent(path) }
    private var readyURL: URL { session.appendingPathComponent(Self.readyFile) }

    /// A demo started and was not undone yet.
    var hasOpenSession: Bool { files.fileExists(atPath: readyURL.path) }

    /// Copies the storage. Throws without leaving a session, and the demo must not start then.
    func begin() throws {
        // An open session holds the state to go back to. Neither may a new copy replace it, nor may a new demo rely on it.
        if hasOpenSession { throw Failure.openSession }
        try removeIfPresent(session)
        do {
            try files.createDirectory(at: copyURL(""), withIntermediateDirectories: true)
            let present = Self.guardedPaths.filter { files.fileExists(atPath: support.appendingPathComponent($0).path) }
            for path in present {
                try files.copyItem(at: support.appendingPathComponent(path), to: copyURL(path))
            }
            let saved = defaults.persistentDomain(forName: domain) ?? [:]
            let data = try PropertyListSerialization.data(fromPropertyList: saved, format: .binary, options: 0)
            try data.write(to: session.appendingPathComponent(Self.defaultsFile), options: .atomic)
            try PropertyListEncoder().encode(present).write(to: readyURL, options: .atomic)
        } catch {
            try? removeIfPresent(session)
            throw error
        }
    }

    /// Puts the copy back. When a step fails the session stays open, and the app must not go on as the real one before a later
    /// try has succeeded: that try would replace what the person did in between.
    func end() throws {
        guard hasOpenSession else {
            try removeIfPresent(session)
            return
        }
        let present = try PropertyListDecoder().decode([String].self, from: Data(contentsOf: readyURL))
        let data = try Data(contentsOf: session.appendingPathComponent(Self.defaultsFile))
        let saved = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any] ?? [:]
        for path in Self.guardedPaths {
            let target = support.appendingPathComponent(path), copy = copyURL(path)
            // An earlier try has already put this one back.
            if present.contains(path), !files.fileExists(atPath: copy.path) { continue }
            try removeIfPresent(target)
            if present.contains(path) { try files.moveItem(at: copy, to: target) }
        }
        restoreDefaults(saved)
        try files.removeItem(at: readyURL)
        try? removeIfPresent(session)
    }

    /// Changes only the keys that differ, so observers of the others hear nothing.
    private func restoreDefaults(_ saved: [String: Any]) {
        let current = defaults.persistentDomain(forName: domain) ?? [:]
        for key in current.keys where saved[key] == nil { defaults.removeObject(forKey: key) }
        for (key, value) in saved where !((current[key] as? NSObject)?.isEqual(value) ?? false) { defaults.set(value, forKey: key) }
    }

    private func removeIfPresent(_ url: URL) throws {
        if files.fileExists(atPath: url.path) { try files.removeItem(at: url) }
    }
}
