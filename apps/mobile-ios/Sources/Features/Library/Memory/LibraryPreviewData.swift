import Foundation

/// In-memory Library and artifact data strictly for tests and the preview client used in Preview/Demo mode.
/// The production client never conforms through this type.
public final class PreviewLibraryClient: GoatLibraryClientProtocol, GoatArtifactsClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var projectsByMachine: [String: [LibraryProject]]
    private var capabilitiesByMachine: [String: [String]]
    private var memoryByMachine: [String: (status: HostMemoryStatusSnapshot, files: [HostMemoryFileEntry], contents: [String: String])]
    private var details: [String: ArtifactDetail]
    private var texts: [String: String]
    /// The text of a version that is not the artifact's latest any more, by version id.
    private var earlierTexts: [String: String] = [:]
    private var botNotesByMachine: [String: BotNotesSnapshot]
    private var botFilesByMachine: [String: [LibraryBotFileEntry]]
    private var archivedThreadsByMachine: [String: [ThreadSummary]]

    /// The shared demo data used by `PreviewGoatCoreClient`.
    public static let demo = PreviewLibraryClient()

    /// Demo Mode's library: these projects, memory pages by path and artifacts with their text, and nothing else.
    init(projects: [String: [LibraryProject]], memory: [String: [String: String]], artifacts: [(ArtifactDetail, String)]) {
        projectsByMachine = projects
        capabilitiesByMachine = memory.mapValues { _ in [goat2PhoneCapabilityHostMemory] }
        memoryByMachine = memory.mapValues { pages in
            let files = pages.keys.sorted().map { HostMemoryFileEntry(path: $0, bytes: pages[$0]?.utf8.count ?? 0) }
            return (HostMemoryStatusSnapshot(syncEnabled: true, fileCount: files.count, conflictCount: 0), files, pages)
        }
        details = Dictionary(artifacts.map { ($0.0.artifact.artifactId, $0.0) }, uniquingKeysWith: { first, _ in first })
        texts = Dictionary(artifacts.map { ($0.0.artifact.artifactId, $0.1) }, uniquingKeysWith: { first, _ in first })
        botNotesByMachine = [:]
        botFilesByMachine = [:]
        archivedThreadsByMachine = [:]
    }

    public init() {
        let base = Date(timeIntervalSince1970: 1_766_100_000)
        projectsByMachine = [
            "mac-studio": [
                LibraryProject(id: "goat2", machineID: "mac-studio", title: "goat2", workspaceRoot: "~/Developer/goat2", activeThreadCount: 4),
                LibraryProject(id: "pen-node", machineID: "mac-studio", title: "pen-node", workspaceRoot: "~/Developer/pen-node", activeThreadCount: 1),
                LibraryProject(id: "design", machineID: "mac-studio", title: "design-system", workspaceRoot: "~/Developer/design-system", activeThreadCount: 0),
            ],
        ]
        capabilitiesByMachine = ["mac-studio": [goat2PhoneCapabilityHostMemory], "macbookpro2": [], "cc-linux-01": [goat2PhoneCapabilityHostMemory]]
        let profile = "---\ntitle: About me\n---\n# About me\n<!-- fact:1 observed:2026-12-02 src:thread -->\n- Prefers Korean replies for chat, English for code.\n- Reviews pull requests on the phone.\n"
        let project = "---\ntitle: GOAT 2 native port\n---\n## Status\n- iOS Library tab follows the RN screen. <!-- observed:2026-12-19 src:lane-s5 -->\n- Android trunk lands next week.\n\n## Commands\n```\nswift test --filter Library\n```\n"
        memoryByMachine = [
            "mac-studio": (
                HostMemoryStatusSnapshot(syncEnabled: true, fileCount: 6, conflictCount: 1),
                [
                    HostMemoryFileEntry(path: "me/profile.md", bytes: 1_240, title: "About me"),
                    HostMemoryFileEntry(path: "people/ada.md", bytes: 860, title: "Ada", subtitle: "Design lead"),
                    HostMemoryFileEntry(path: "work/goat2-native.md", bytes: 3_420, title: "GOAT 2 native port"),
                    HostMemoryFileEntry(path: "work/pen-relay.md", bytes: 2_105, hasConflict: true),
                    HostMemoryFileEntry(path: "playbooks/release.md", bytes: 5_870, title: "Release playbook"),
                    HostMemoryFileEntry(path: "index.md", bytes: 412),
                ],
                ["me/profile.md": profile, "work/goat2-native.md": project]
            ),
        ]
        let report = ArtifactRecord(
            artifactId: "art_latency", title: "Pen relay latency report", kind: "markdown", latestVersion: 3,
            latestVersionId: "v_lat_3", updatedAt: base, createdAt: base.addingTimeInterval(-7_200),
            starred: true, versionCount: 3, pinnedCount: 1
        )
        let chart = ArtifactRecord(
            artifactId: "art_tokens", title: "Daily token burn", kind: "chart_json", latestVersion: 2,
            latestVersionId: "v_tok_2", updatedAt: base.addingTimeInterval(-900), createdAt: base.addingTimeInterval(-5_400),
            versionCount: 2, pinnedCount: 0
        )
        let page = ArtifactRecord(
            artifactId: "art_beta", title: "iOS beta dashboard", kind: "html", latestVersion: 1,
            latestVersionId: "v_beta_1", updatedAt: base.addingTimeInterval(-2_400), createdAt: base.addingTimeInterval(-2_400),
            versionCount: 1, pinnedCount: 0
        )
        let code = ArtifactRecord(
            artifactId: "art_backoff", title: "pen_retry_backoff.swift", kind: "code", latestVersion: 2,
            latestVersionId: "v_back_2", updatedAt: base.addingTimeInterval(-4_200), createdAt: base.addingTimeInterval(-8_400),
            versionCount: 2, pinnedCount: 0
        )
        func versions(_ record: ArtifactRecord, pinned: Set<Int> = [], changes: [String]) -> [ArtifactVersionRecord] {
            (1...record.latestVersion).reversed().map { number in
                ArtifactVersionRecord(
                    artifactId: record.artifactId, version: number, versionId: "\(record.artifactId)_v\(number)",
                    contentSha256: "sha256:\(number)", rawBytes: 1_024, pinned: pinned.contains(number),
                    change: changes[number - 1], createdAt: record.updatedAt.addingTimeInterval(Double(number - record.latestVersion) * 3_600)
                )
            }
        }
        details = [
            report.artifactId: ArtifactDetail(artifact: report, versions: versions(report, pinned: [3], changes: ["Created", "Added LAN baseline", "Added Tailscale p95"])),
            chart.artifactId: ArtifactDetail(artifact: chart, versions: versions(chart, changes: ["Created", "Added Thursday"])),
            page.artifactId: ArtifactDetail(artifact: page, versions: versions(page, changes: ["Created"])),
            code.artifactId: ArtifactDetail(artifact: code, versions: versions(code, changes: ["Created", "Clamped shift"])),
        ]
        texts = [
            report.artifactId: "# Pen relay latency report\n\nReconnects got faster after the native cutover.\n\n- Direct LAN p50: 4 ms\n- Tailscale p95: 14 ms\n- Relay fallback p95: 29 ms\n",
            chart.artifactId: "{\"type\":\"bar\",\"title\":\"Daily token burn\",\"labels\":[\"Mon\",\"Tue\",\"Wed\",\"Thu\"],\"values\":[4.2,6.8,5.4,7.1],\"unit\":\"M\"}",
            page.artifactId: "<!doctype html><html><body><h1>iOS beta</h1><p>All checks green.</p></body></html>",
            code.artifactId: "import Foundation\n\npublic func penRetryDelayMillis(attempt: Int) -> Int {\n    let clamped = max(0, min(attempt, 10))\n    return min(30_000, 250 * (1 << clamped))\n}\n",
        ]
        botNotesByMachine = [
            "mac-studio": BotNotesSnapshot(
                revision: "preview-rev-1",
                notes: [
                    BotNoteEntry(index: 0, date: "2026-12-20", text: "Reply in Korean for chat, English for code."),
                    BotNoteEntry(index: 1, date: "2026-12-21", text: "Keep PR summaries concise with exact commit SHAs."),
                ],
                truncated: false
            ),
        ]
        botFilesByMachine = [
            "mac-studio": [
                LibraryBotFileEntry(relativePath: "reports/pen-latency-report.md", sizeBytes: 4_096, updatedAt: base, artifactID: report.artifactId),
                LibraryBotFileEntry(relativePath: "charts/token-burn.png", sizeBytes: 64_512, updatedAt: base.addingTimeInterval(-900), artifactID: chart.artifactId),
            ],
        ]
        archivedThreadsByMachine = [
            "mac-studio": [
                ThreadSummary(
                    id: "mac-studio::thr-archived-demo",
                    title: "Legacy Expo migration cleanup",
                    projectName: "goat2",
                    machineName: "Mac Studio",
                    previewText: "Archived after Build 15 cutover",
                    runState: .idle,
                    unreadCount: 0,
                    isPinned: false,
                    isArchived: true,
                    machineID: "mac-studio",
                    updatedAt: base.addingTimeInterval(-3_600)
                ),
            ],
        ]
    }

    // MARK: - Library

    public func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        lock.withLock { projectsByMachine[machineID] ?? [] }
    }

    public func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        lock.withLock { capabilitiesByMachine[machineID] ?? [] }
    }

    public func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        lock.withLock {
            guard let memory = memoryByMachine[machineID] else {
                return HostMemorySnapshot(status: nil, files: [], available: true)
            }
            return HostMemorySnapshot(status: memory.status, files: memory.files, available: true)
        }
    }

    public func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        try lock.withLock {
            guard let memory = memoryByMachine[machineID], let entry = memory.files.first(where: { $0.path == path }) else {
                throw HostMemoryLocalError.notFound
            }
            return HostMemoryFileDocument(path: path, content: memory.contents[path] ?? "", bytes: entry.bytes)
        }
    }

    public func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        _ = botID
        return lock.withLock { botNotesByMachine[machineID] ?? BotNotesSnapshot(revision: nil, notes: [], truncated: false) }
    }

    public func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] {
        lock.withLock { botFilesByMachine[machineID] ?? [] }
    }

    public func loadArchivedThreads(machineID: String) async -> [ThreadSummary] {
        lock.withLock { archivedThreadsByMachine[machineID] ?? [] }
    }

    public func deleteArchivedThread(machineID: String, threadID: String) async throws {
        lock.withLock {
            archivedThreadsByMachine[machineID]?.removeAll {
                $0.id == threadID || HostScopedThreadID.rawThreadID(from: $0.id) == HostScopedThreadID.rawThreadID(from: threadID)
            }
        }
    }

    // MARK: - Artifacts

    private func detail(_ id: String) throws -> ArtifactDetail {
        guard let detail = details[id] else { throw ArtifactsClientError.notFound(message: nil) }
        return detail
    }

    private func store(_ artifact: ArtifactRecord, versions: [ArtifactVersionRecord]) -> ArtifactDetail {
        let updated = ArtifactDetail(artifact: artifact, versions: versions)
        details[artifact.artifactId] = updated
        return updated
    }

    private func record(_ old: ArtifactRecord, title: String? = nil, starred: Bool? = nil, latest: Int? = nil, pinned: Int? = nil, versions: Int? = nil) -> ArtifactRecord {
        ArtifactRecord(
            artifactId: old.artifactId, title: title ?? old.title, kind: old.kind, latestVersion: latest ?? old.latestVersion,
            latestVersionId: latest.map { "\(old.artifactId)_v\($0)" } ?? old.latestVersionId, updatedAt: old.updatedAt,
            createdAt: old.createdAt, starred: starred ?? old.starred, versionCount: versions ?? old.versionCount,
            pinnedCount: pinned ?? old.pinnedCount
        )
    }

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        lock.withLock { machineID == "mac-studio" ? details.values.map(\.artifact) : [] }
    }

    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        try lock.withLock { try detail(artifactID) }
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        try lock.withLock {
            let found = try detail(artifactID)
            guard let entry = found.versions.first(where: { $0.version == version }) else {
                throw ArtifactsClientError.notFound(message: nil)
            }
            return ArtifactText(artifact: found.artifact, version: entry, text: earlierTexts[entry.versionId] ?? texts[artifactID] ?? "")
        }
    }

    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
        try lock.withLock {
            let found = try detail(artifactID)
            let versions = found.versions.map { entry in
                ArtifactVersionRecord(
                    artifactId: entry.artifactId, version: entry.version, versionId: entry.versionId,
                    contentSha256: entry.contentSha256, rawBytes: entry.rawBytes,
                    pinned: entry.version == version ? pinned : entry.pinned, change: entry.change, createdAt: entry.createdAt
                )
            }
            return store(record(found.artifact, pinned: versions.filter(\.pinned).count), versions: versions)
        }
    }

    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        try lock.withLock {
            let found = try detail(artifactID)
            return store(record(found.artifact, title: title), versions: found.versions)
        }
    }

    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        try lock.withLock {
            let found = try detail(artifactID)
            return store(record(found.artifact, starred: starred), versions: found.versions)
        }
    }

    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        try lock.withLock {
            let found = try detail(artifactID)
            guard found.artifact.latestVersion == expectedVersion else { throw ArtifactsClientError.versionConflict(message: nil) }
            details.removeValue(forKey: artifactID)
        }
    }

    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
        try lock.withLock {
            let found = try detail(artifactID)
            guard found.artifact.latestVersion == expectedVersion else { throw ArtifactsClientError.versionConflict(message: nil) }
            let next = expectedVersion + 1
            let entry = ArtifactVersionRecord(
                artifactId: artifactID, version: next, versionId: "\(artifactID)_v\(next)", contentSha256: "sha256:\(next)",
                rawBytes: 1_024, pinned: false, change: "Restored v\(version)", createdAt: found.artifact.updatedAt
            )
            let restored = found.versions.first { $0.version == version }.flatMap { earlierTexts[$0.versionId] }
            for older in found.versions where earlierTexts[older.versionId] == nil { earlierTexts[older.versionId] = texts[artifactID] }
            if let restored { texts[artifactID] = restored }
            let updated = store(record(found.artifact, latest: next, versions: found.versions.count + 1), versions: [entry] + found.versions)
            return ArtifactWrite(artifact: updated.artifact, version: entry)
        }
    }
}

extension PreviewLibraryClient {
    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        try lock.withLock {
            let found = try detail(artifactID)
            guard found.artifact.latestVersion == expectedVersion else { throw ArtifactsClientError.versionConflict(message: nil) }
            for version in found.versions where earlierTexts[version.versionId] == nil { earlierTexts[version.versionId] = texts[artifactID] }
            texts[artifactID] = text
            let next = expectedVersion + 1
            let entry = ArtifactVersionRecord(
                artifactId: artifactID, version: next, versionId: "\(artifactID)_v\(next)", contentSha256: "sha256:\(next)",
                rawBytes: text.utf8.count, pinned: false, change: "Edited", createdAt: found.artifact.updatedAt
            )
            let updated = store(record(found.artifact, latest: next, versions: found.versions.count + 1), versions: [entry] + found.versions)
            return ArtifactWrite(artifact: updated.artifact, version: entry)
        }
    }
}

extension PreviewGoatCoreClient: GoatLibraryClientProtocol, GoatArtifactsClientProtocol {
    private var library: PreviewLibraryClient { demoMode?.library ?? .demo }

    public func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        await library.loadLibraryProjects(machineID: machineID)
    }

    public func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        try await library.loadPhoneCapabilities(machineID: machineID)
    }

    public func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        try await library.loadHostMemorySnapshot(machineID: machineID)
    }

    public func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        try await library.readHostMemoryFile(machineID: machineID, path: path)
    }

    public func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        try await library.loadBotNotes(machineID: machineID, botID: botID)
    }

    public func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] {
        try await library.loadBotFiles(machineID: machineID)
    }

    public func loadArchivedThreads(machineID: String) async -> [ThreadSummary] {
        await library.loadArchivedThreads(machineID: machineID)
    }

    public func deleteArchivedThread(machineID: String, threadID: String) async throws {
        try await library.deleteArchivedThread(machineID: machineID, threadID: threadID)
    }

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        try await library.listArtifacts(machineID: machineID)
    }

    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        try await library.getArtifact(machineID: machineID, artifactID: artifactID)
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        try await library.readArtifactText(machineID: machineID, artifactID: artifactID, version: version)
    }

    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
        try await library.setArtifactPinned(machineID: machineID, artifactID: artifactID, version: version, pinned: pinned)
    }

    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        try await library.renameArtifact(machineID: machineID, artifactID: artifactID, title: title)
    }

    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        try await library.setArtifactStarred(machineID: machineID, artifactID: artifactID, starred: starred)
    }

    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        try await library.deleteArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion)
    }

    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
        try await library.restoreArtifact(machineID: machineID, artifactID: artifactID, version: version, expectedVersion: expectedVersion)
    }

    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        try await library.updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text)
    }
}
