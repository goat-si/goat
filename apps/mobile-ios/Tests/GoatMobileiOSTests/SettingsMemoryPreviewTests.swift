import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory preview")
struct SettingsMemoryPreviewTests {
    @Test func previewResetBotMemoryRemovesOnlyThatBotAndItsHistory() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let path = "bots/ops-bot/MEMORY.md"
        let created = try await client.writeMemoryFile(environmentID: environment, path: path, content: "Bot preview note", baseRevision: "")
        _ = try await client.writeMemoryFile(environmentID: environment, path: path, content: "Changed bot note", baseRevision: created.revision)
        let result = try await client.resetBotMemory(environmentID: environment, botID: "ops-bot")
        #expect(result.removedFiles == [path])
        #expect(result.removedCount == 1 && result.scrubbedHistoryEntries == 1)
        let files = try await client.listMemoryFiles(environmentID: environment, includeConflicts: true)
        #expect(files.map(\.path) == ["USER.md"])
        do {
            _ = try await client.readMemoryFile(environmentID: environment, path: path, includeHistory: true)
            Issue.record("Reset bot memory must not remain readable")
        } catch { }
    }
    @Test func previewProvidesGoat2SnapshotInputs() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeMemoryStatus(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        let status = try #require(try await iterator.next())
        #expect(status.enabled)
        #expect(status.deviceId == "device-1")
        let history = try await client.listMemoryHistoryRuns(environmentID: environment, limit: 100)
        #expect(history.first?.files.first?.path == "USER.md")
        let prompt = try await client.loadMemoryEffectivePrompt(environmentID: environment)
        #expect(prompt.slots.first?.path == "USER.md")
        let sources = try await client.loadMemoryExternalSources(environmentID: environment)
        #expect(sources.sources.isEmpty)
    }

    @Test func previewStatusFeedTracksSettingsChanges() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeMemoryStatus(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        #expect(try await iterator.next()?.enabled == true)
        try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryEnabled: false))
        #expect(try await iterator.next()?.enabled == false)
    }

    @Test func previewFileMutationNotifiesStatusSubscribers() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeMemoryStatus(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        _ = try await iterator.next()
        let original = try await client.readMemoryFile(environmentID: environment, path: "USER.md", includeHistory: false)
        _ = try await client.removeMemoryFile(environmentID: environment, path: original.path, baseRevision: original.revision)
        try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryEnabled: false))
        // The remove event precedes the settings event and retains the old enabled value.
        let first = try await iterator.next()
        #expect(first?.enabled == true)
        if first?.enabled == true { #expect(try await iterator.next()?.enabled == false) }
    }
    @Test func previewSearchAndForgetFollowCurrentFiles() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let search = try await client.searchMemory(environmentID: environment, query: "Synthetic")
        #expect(search.hits.map(\.path) == ["USER.md"])
        let forgotten = try await client.forgetMemoryFile(environmentID: environment, path: "USER.md")
        #expect(forgotten.removedFiles == ["USER.md"])
        let after = try await client.searchMemory(environmentID: environment, query: "Synthetic")
        #expect(after.hits.isEmpty)
        let prompt = try await client.loadMemoryEffectivePrompt(environmentID: environment)
        #expect(!prompt.rendered.contains("Synthetic memory body"))
        let history = try await client.listMemoryHistoryRuns(environmentID: environment, limit: 100)
        #expect(!history.flatMap(\.files).contains { $0.unifiedDiff.contains("Synthetic memory body") })
    }
    @Test func previewRemoveUndoAndRevisionConflict() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let original = try await client.readMemoryFile(environmentID: environment, path: "USER.md", includeHistory: false)
        _ = try await client.removeMemoryFile(environmentID: environment, path: original.path, baseRevision: original.revision)
        #expect(try await client.listMemoryFiles(environmentID: environment, includeConflicts: true).isEmpty)
        _ = try await client.writeMemoryFile(environmentID: environment, path: original.path, content: original.content, baseRevision: "")
        let restored = try await client.readMemoryFile(environmentID: environment, path: original.path, includeHistory: false)
        #expect(restored.content == original.content)
        do {
            _ = try await client.writeMemoryFile(environmentID: environment, path: original.path, content: "stale", baseRevision: original.revision)
            Issue.record("A stale revision must fail")
        } catch { }
        let current = try await client.readMemoryFile(environmentID: environment, path: original.path, includeHistory: false)
        #expect(current.content == original.content)
    }

    @Test func previewPromptFollowsTheCurrentFile() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let document = try await client.readMemoryFile(environmentID: environment, path: "USER.md", includeHistory: false)
        _ = try await client.writeMemoryFile(environmentID: environment, path: document.path, content: "Updated body", baseRevision: document.revision)
        let prompt = try await client.loadMemoryEffectivePrompt(environmentID: environment)
        #expect(prompt.rendered.contains("Updated body"))
        #expect(!prompt.rendered.contains("Synthetic memory body"))
    }
    @Test func settingsFeedReflectsMutations() async throws {
        let client = PreviewGoatCoreClient()
        let stream = try await client.subscribeMemorySettings(environmentID: "synthetic-selected-tunnel")
        var iterator = stream.makeAsyncIterator()
        let initial = try #require(try await iterator.next())
        #expect(initial.settings.memoryEnabled)
        try await client.updateMemorySettings(environmentID: "synthetic-selected-tunnel", patch: .init(memoryEnabled: false))
        let changed = try #require(try await iterator.next())
        #expect(!changed.settings.memoryEnabled)
        #expect(changed.settings.episodicRetention == initial.settings.episodicRetention)
        let otherStream = try await client.subscribeMemorySettings(environmentID: "synthetic-device")
        var otherIterator = otherStream.makeAsyncIterator()
        #expect(try await otherIterator.next()?.settings.memoryEnabled == true)
    }
    @Test func previewReturnsReadableHostFiles() async throws {
        let client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
        let snapshot = try await client.loadHostMemorySnapshot(environmentID: "synthetic-selected-tunnel")
        #expect(snapshot.available)
        let file = try #require(snapshot.files.first)
        let document = try await client.readHostMemoryFile(environmentID: "synthetic-selected-tunnel", path: file.path)
        #expect(document.path == file.path)
        #expect(!document.content.isEmpty)
    }

    @Test func previewPropagatesConfiguredErrors() async throws {
        let client = PreviewGoatCoreClient()
        client.forcedError = .environmentOffline(environmentID: "synthetic-selected-tunnel")
        do {
            _ = try await client.loadHostMemorySnapshot(environmentID: "synthetic-selected-tunnel")
            Issue.record("Expected the configured error")
        } catch let error as GoatCoreError {
            #expect(error == .environmentOffline(environmentID: "synthetic-selected-tunnel"))
        }
    }

    @Test func previewGoat2FileCallsReadTheSameFixture() async throws {
        let client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
        let files = try await client.listMemoryFiles(environmentID: "synthetic-selected-tunnel", includeConflicts: true)
        let file = try #require(files.first)
        let document = try await client.readMemoryFile(
            environmentID: "synthetic-selected-tunnel", path: file.path, includeHistory: true
        )
        #expect(document.path == file.path)
        #expect(document.content == "Synthetic memory body")
    }

    @Test func previewFileHistoryTracksEditsAndForgetScrubsIt() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let original = try await client.readMemoryFile(environmentID: environment, path: "USER.md", includeHistory: false)
        let edit = try await client.writeMemoryFile(environmentID: environment, path: original.path,
            content: "Updated body", baseRevision: original.revision)
        let withoutHistory = try await client.readMemoryFile(environmentID: environment, path: original.path, includeHistory: false)
        #expect(withoutHistory.history == nil)
        let withHistory = try await client.readMemoryFile(environmentID: environment, path: original.path, includeHistory: true)
        #expect(withHistory.revision == edit.revision)
        #expect(withHistory.history?.contains { $0.content == original.content } == true)
        _ = try await client.forgetMemoryFile(environmentID: environment, path: original.path)
        _ = try await client.writeMemoryFile(environmentID: environment, path: original.path, content: "New body", baseRevision: "")
        let recreated = try await client.readMemoryFile(environmentID: environment, path: original.path, includeHistory: true)
        #expect(recreated.history?.contains { $0.content == original.content || $0.content == "Updated body" } == false)
    }

    @Test func previewRejectsUnknownRetentionWithoutChangingSettings() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        do {
            try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryEpisodicRetention: "unknown"))
            Issue.record("Unknown retention must be rejected")
        } catch { }
        let stream = try await client.subscribeMemorySettings(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        let state = try #require(try await iterator.next())
        #expect(state.settings.episodicRetention == "90d")
    }

    @Test func previewDreamConsentUsesAvailableProviders() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let providers = try await client.loadMemoryDreamProviders(environmentID: environment)
        #expect(providers.contains { $0.instanceId == "codex" && $0.canAuthorize })
        #expect(providers.contains { $0.instanceId == "cursor" && !$0.canAuthorize })
        try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryDreamAuthorizedProviders: ["codex", " codex "]))
        do {
            try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryDreamAuthorizedProviders: ["bad id"]))
            Issue.record("Invalid provider IDs must be rejected")
        } catch { }
        do {
            try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryDreamAuthorizedProviders: Array(repeating: "codex", count: 129)))
            Issue.record("Oversized provider lists must be rejected before deduplication")
        } catch { }
        let stream = try await client.subscribeMemorySettings(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        let current = try #require(try await iterator.next())
        #expect(current.settings.dreamAuthorizedProviders == ["codex"])
        try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryDreamAuthorizedProviders: []))
        let revoked = try #require(try await iterator.next())
        #expect(revoked.settings.dreamAuthorizedProviders.isEmpty)
    }

    @Test func previewSettingsAccessCanBeRevokedAndRestored() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeMemorySettings(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        #expect(try await iterator.next()?.state == "writable")
        try client.setPreviewMemorySettingsAccess(environmentID: environment, state: "no_permission")
        #expect(try await iterator.next()?.state == "no_permission")
        do {
            try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryEnabled: false))
            Issue.record("Read-only settings must reject writes")
        } catch { }
        try client.setPreviewMemorySettingsAccess(environmentID: environment, state: "outdated")
        let outdated = try #require(try await iterator.next())
        #expect(outdated.state == "outdated" && outdated.settings.memoryEnabled)
        do {
            try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryEnabled: false))
            Issue.record("Outdated settings must reject writes")
        } catch { }
        try client.setPreviewMemorySettingsAccess(environmentID: environment, state: "writable")
        let writable = try #require(try await iterator.next())
        #expect(writable.state == "writable" && writable.settings.memoryEnabled)
        try await client.updateMemorySettings(environmentID: environment, patch: .init(memoryEnabled: false))
        #expect(try await iterator.next()?.settings.memoryEnabled == false)
    }
}
