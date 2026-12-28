import Foundation

/// 30-second TTL cache for `rescan_global_skills` matching Desktop `composerSkillCatalogFeed.ts:10`.
@MainActor
final class NewTaskComposerSkillCache {
    static let shared = NewTaskComposerSkillCache()
    private static let ttl: TimeInterval = 30

    private struct Entry {
        let fetchedAt: Date
        let skills: [GlobalSkillRecord]
    }

    private var entries: [String: Entry] = [:]

    func skills(
        environmentID: String,
        cwd: String?,
        client: any GoatCoreClientProtocol,
        forceRefresh: Bool = false
    ) async throws -> [GlobalSkillRecord] {
        let key = "\(environmentID)|\(cwd ?? "")"
        let now = Date()
        if !forceRefresh, let cached = entries[key], now.timeIntervalSince(cached.fetchedAt) < Self.ttl {
            return cached.skills
        }
        guard let secClient = client as? any GoatSecondarySettingsClientProtocol else {
            return entries[key]?.skills ?? []
        }
        let inv = try await secClient.rescanGlobalSkills(
            environmentID: environmentID,
            threadID: nil,
            cwd: cwd,
            includeBuiltIn: true
        )
        entries[key] = Entry(fetchedAt: now, skills: inv.skills)
        return inv.skills
    }
}

/// 15-second TTL cache for `list_desktop_apps` so typing `@app:Safari` never fires an RPC per keystroke.
@MainActor
final class NewTaskComposerDesktopAppsCache {
    static let shared = NewTaskComposerDesktopAppsCache()
    private static let ttl: TimeInterval = 15

    private struct Entry {
        let fetchedAt: Date
        let listing: NewTaskDesktopAppsListing
    }

    private var entries: [String: Entry] = [:]

    func listing(
        environmentID: String,
        client: any NewTaskMentionAppsClientProtocol,
        forceRefresh: Bool = false
    ) async throws -> NewTaskDesktopAppsListing {
        let now = Date()
        if !forceRefresh, let cached = entries[environmentID], now.timeIntervalSince(cached.fetchedAt) < Self.ttl {
            return cached.listing
        }
        let fetched = try await client.listNewTaskDesktopAppsListing(environmentID: environmentID)
        entries[environmentID] = Entry(fetchedAt: now, listing: fetched)
        return fetched
    }
}
