import Foundation
import Observation

/// The Library Artifacts list (RN `ArtifactsBrowser.tsx` list half: `ScopedArtifacts` `loadList` and the
/// list render at `:815-939`), backed by Rust `CacheShellHandle` offline persistence so cached lists stay
/// browsable across cold restarts.
@Observable
@MainActor
public final class ArtifactsBrowserModel {
    public enum ListState: Sendable, Equatable {
        case loading
        /// An empty message means the screen uses its own words.
        case error(message: String)
        case ready(records: [ArtifactRecord], source: ArtifactSource)
    }

    public let machineID: String
    public let machineLabel: String
    public private(set) var listState: ListState = .loading
    public var kind: String = "all"
    /// Artifacts this phone has seen with a pinned version (RN `pinnedIds`).
    public private(set) var pinnedIDs: Set<String> = []
    /// Live invalidation epoch incremented whenever `artifact_updated`/`artifact_changed` or a write occurs.
    public private(set) var cacheEpoch: UInt64 = 0
    private let client: any GoatArtifactsClientProtocol
    private var listGeneration: UInt64 = 0

    /// False for a core client without artifact calls: loading again cannot succeed, so no Retry is offered.
    public var canLoad: Bool { !(client is UnattachedArtifactsClient) }

    public init(client: any GoatArtifactsClientProtocol, machineID: String, machineLabel: String) {
        self.client = client
        self.machineID = machineID
        self.machineLabel = machineLabel
    }

    /// RN `loadList` (`ArtifactsBrowser.tsx:315-347`) with Rust `CacheShellHandle` offline cache fallback:
    /// disconnected machines serve cached lists with a `.cached` badge (or the connect card when uncached),
    /// a denial clears stale data and shows the error card, and a newer load always wins over an older one.
    public func loadList(connected: Bool) async {
        listGeneration &+= 1
        let generation = listGeneration
        let cached = await client.cachedArtifactsList(machineID: machineID)
        guard generation == listGeneration else { return }
        if let cached {
            pinnedIDs = await client.cachedPinnedArtifactIDs(machineID: machineID, records: cached.records)
            guard generation == listGeneration else { return }
            listState = .ready(records: cached.records, source: .cached(savedAt: cached.savedAt))
        }
        guard connected else {
            if cached == nil {
                listState = .error(message: "")
            }
            return
        }
        if cached == nil {
            listState = .loading
        }
        do {
            let records = try await client.listArtifacts(machineID: machineID)
            KnownArtifacts.shared.remember(records)
            guard generation == listGeneration else { return }
            cacheEpoch = client.artifactCacheEpoch(machineID: machineID)
            pinnedIDs = await client.cachedPinnedArtifactIDs(machineID: machineID, records: records)
            guard generation == listGeneration else { return }
            listState = .ready(records: records, source: .live)
        } catch is CancellationError {
            return
        } catch {
            guard generation == listGeneration else { return }
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified {
                pinnedIDs = []
                ArtifactRecordCache.shared.clear(machineID: machineID)
                await client.clearCachedArtifacts(machineID: machineID)
                guard generation == listGeneration else { return }
                listState = .error(message: "")
            } else if cached == nil {
                listState = .error(message: classified.hostMessage ?? "")
            }
        }
    }

    /// Subscribes to live `artifact_updated` / `artifact_changed` frames for `machineID`, bumping `cacheEpoch`
    /// and reconciling the visible list immediately; cancels cleanly when the owning view disappears.
    public func observeLiveChanges(connected: Bool) async {
        guard connected, canLoad else { return }
        for await event in client.subscribeArtifactChanges(machineID: machineID) {
            if Task.isCancelled { break }
            cacheEpoch = max(cacheEpoch &+ 1, event.cacheEpoch)
            applyLiveChange(event)
        }
    }

    public func applyLiveChange(_ event: ArtifactChangeEvent) {
        guard case .ready(var records, _) = listState else { return }
        if event.deleted {
            records.removeAll { $0.artifactId == event.artifact.artifactId }
            pinnedIDs.remove(event.artifact.artifactId)
        } else if let idx = records.firstIndex(where: { $0.artifactId == event.artifact.artifactId }) {
            records[idx] = event.artifact
        } else {
            records.insert(event.artifact, at: 0)
        }
        listState = .ready(records: records, source: .live)
    }

    @discardableResult
    public func createArtifact(
        title: String,
        kind: String,
        text: String,
        projectID: String? = nil,
        threadID: String? = nil
    ) async throws -> ArtifactWrite {
        let write = try await client.createArtifact(
            machineID: machineID,
            title: title,
            kind: kind,
            text: text,
            projectID: projectID,
            threadID: threadID
        )
        cacheEpoch = max(cacheEpoch &+ 1, client.artifactCacheEpoch(machineID: machineID))
        applyLiveChange(ArtifactChangeEvent(machineID: machineID, artifact: write.artifact, deleted: false, cacheEpoch: cacheEpoch))
        return write
    }

    @discardableResult
    public func promoteArtifact(
        threadID: String,
        path: String,
        title: String? = nil,
        kind: String? = nil
    ) async throws -> ArtifactWrite {
        let write = try await client.promoteArtifact(
            machineID: machineID,
            threadID: threadID,
            path: path,
            title: title,
            kind: kind
        )
        cacheEpoch = max(cacheEpoch &+ 1, client.artifactCacheEpoch(machineID: machineID))
        applyLiveChange(ArtifactChangeEvent(machineID: machineID, artifact: write.artifact, deleted: false, cacheEpoch: cacheEpoch))
        return write
    }

    public func groups(query: String) -> ArtifactListGroups? {
        guard case .ready(let records, _) = listState else { return nil }
        return ArtifactsModel.group(records, pinnedIDs: pinnedIDs, query: query, kind: kind)
    }

    /// "No matching artifacts" when a search or kind filter is on, else "No artifacts yet" (`:901`).
    public func emptyTitle(query: String) -> String {
        let filtering = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || kind != "all"
        return filtering ? GoatL10n.sourceText("No matching artifacts") : GoatL10n.sourceText("No artifacts yet")
    }

    /// Title and body of the error card (`ArtifactsBrowser.tsx:847-872`).
    public func errorCopy(message: String, connected: Bool) -> (title: String, body: String) {
        let title = connected ? GoatL10n.sourceText("Could not load artifacts") : GoatL10n.sourceText("Connect to \(machineLabel) to browse artifacts")
        let body: String
        if !message.isEmpty {
            body = message
        } else {
            body = connected ? GoatL10n.sourceText("Try again in a moment.") : GoatL10n.sourceText("Artifacts you open while connected stay readable here offline.")
        }
        return (title, body)
    }

    /// RN row subtitle "v{version} · {kind} · {source}" (`ArtifactsBrowser.tsx:192-196`).
    public nonisolated static func rowSubtitle(_ record: ArtifactRecord, source: ArtifactSource) -> String {
        "v\(record.latestVersion) · \(ArtifactsModel.kindLabel(record.kind)) · \(sourceWord(source))"
    }

    public nonisolated static func sourceWord(_ source: ArtifactSource) -> String {
        switch source {
        case .live: return GoatL10n.sourceText("Live")
        case .cached: return GoatL10n.sourceText("Cached copy")
        case .unavailable: return GoatL10n.sourceText("Not available offline")
        }
    }

    /// RN `SourceBadge` label (`ArtifactsBrowser.tsx:120-128`).
    public nonisolated static func sourceBadgeLabel(_ source: ArtifactSource) -> String {
        switch source {
        case .live: return GoatL10n.sourceText("Live")
        case .cached(let savedAt):
            return GoatL10n.sourceText("Cached copy") + " · " + savedAt.formatted(date: .numeric, time: .standard)
        case .unavailable: return GoatL10n.sourceText("Not available offline")
        }
    }

    public nonisolated static func sourceBadgeSymbol(_ source: ArtifactSource) -> String {
        switch source {
        case .live: return "wifi"
        case .cached: return "clock"
        case .unavailable: return "wifi.slash"
        }
    }
}
