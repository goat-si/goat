import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory V2 tabs")
@MainActor
struct SettingsMemoryV2TabsTests {
    private let online = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
    private let offline = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .offline)

    private func makeGoat2Client() throws -> PreviewGoatCoreClient {
        let client = PreviewGoatCoreClient()
        try client.setPreviewLegacyMemoryAccess(
            environmentID: online.id,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true)
        )
        return client
    }

    @Test func overviewRemoveRequiresConfirmAndSupportsUndoAndConflictNotice() async throws {
        let client = try makeGoat2Client()
        let undoQueue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client, undoQueue: undoQueue)
        await route.load()
        defer { route.stop() }

        route.v2.requestRemove(path: "USER.md")
        #expect(route.v2.confirmRemovePath == "USER.md")
        #expect(route.v2.visibleFiles.map(\.path) == ["USER.md"])

        await route.v2.confirmRemove(path: "USER.md")
        #expect(route.v2.confirmRemovePath == nil)
        #expect(route.v2.visibleFiles.isEmpty)
        #expect(route.v2.undo?.path == "USER.md")
        #expect(route.v2.undo?.queued == false)

        await route.v2.performUndo()
        #expect(route.v2.undo == nil)
        #expect(route.v2.notice == "Restored USER.md")
        #expect(route.v2.visibleFiles.map(\.path) == ["USER.md"])

        // Conflict on undo: remove again, recreate externally, then undo -> conflict notice without overwrite.
        await route.v2.confirmRemove(path: "USER.md")
        _ = try await client.writeMemoryFile(environmentID: online.id, path: "USER.md", content: "External update", baseRevision: "")
        await route.v2.performUndo()
        #expect(route.v2.notice == "A file with that name exists again; nothing was overwritten.")
        let current = try await client.readMemoryFile(environmentID: online.id, path: "USER.md", includeHistory: false)
        #expect(current.content == "External update")
    }

    @Test func offlineUndoQueuesRestoreAndReplaysOnSameDeviceReconnect() async throws {
        let client = try makeGoat2Client()
        let undoQueue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client, undoQueue: undoQueue)
        await route.load()
        defer { route.stop() }

        await route.v2.confirmRemove(path: "USER.md")
        #expect(route.v2.undo?.path == "USER.md")

        await route.updateMachines([offline])
        #expect(route.state == .offline)

        await route.v2.performUndo()
        #expect(route.v2.undo?.queued == true)
        #expect(undoQueue.read()?.path == "USER.md")

        await route.updateMachines([online])
        #expect(route.state == .connected)
        #expect(route.v2.undo == nil)
        #expect(undoQueue.read() == nil)
        let restored = try await client.readMemoryFile(environmentID: online.id, path: "USER.md", includeHistory: false)
        #expect(restored.content == "Synthetic memory body")
    }

    @Test func permanentForgetRequiresConfirmationAndCallsClient() async throws {
        let client = try makeGoat2Client()
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await route.load()
        defer { route.stop() }

        let target = route.v2.visibleFiles[0]
        route.v2.forgetTarget = target
        await route.v2.confirmPermanentForget()
        #expect(route.v2.forgetTarget == nil)
        #expect(route.v2.visibleFiles.isEmpty)
        #expect(route.v2.notice == "Permanently forgot USER.md.")
    }
}
