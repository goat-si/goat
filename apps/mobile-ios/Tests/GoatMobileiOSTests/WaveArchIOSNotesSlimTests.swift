import Foundation
import os
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class WaveArchIOSNotesSlimTests: XCTestCase {

    private static var packageRoot: URL {
        URL(fileURLWithPath: "\(#filePath)")
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    // MARK: - 1. Monolith Decomposition Ceiling (< 800 lines) & Wiring Guards

    func testAllOwnedNotesDevToolsAndI18nFilesAreUnder800Lines() throws {
        let fm = FileManager.default
        let notesDir = Self.packageRoot.appendingPathComponent("Sources/Features/Notes")
        let i18nDir = Self.packageRoot.appendingPathComponent("Sources/Core/I18n")
        let devToolsDir = Self.packageRoot.appendingPathComponent("Sources/Features/DevTools")

        var checkedFiles: [URL] = []
        for dir in [notesDir, i18nDir] {
            let entries = try fm.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
                .filter { $0.pathExtension == "swift" }
                .sorted { $0.lastPathComponent < $1.lastPathComponent }
            XCTAssertFalse(entries.isEmpty, "Expected Swift files in \(dir.lastPathComponent)")
            checkedFiles.append(contentsOf: entries)
        }

        let devToolsEntries = try fm.contentsOfDirectory(at: devToolsDir, includingPropertiesForKeys: nil)
            .filter {
                $0.pathExtension == "swift" && (
                    $0.lastPathComponent.hasPrefix("LiveGoatCoreClient+FilesAndTerminal")
                        || $0.lastPathComponent == "GoatCoreDiffAndFilesModels.swift"
                )
            }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
        XCTAssertFalse(devToolsEntries.isEmpty, "Expected owned DevTools Swift files")
        checkedFiles.append(contentsOf: devToolsEntries)

        for file in checkedFiles {
            let content = try String(contentsOf: file, encoding: .utf8)
            let lineCount = content.split(separator: "\n", omittingEmptySubsequences: false).count
            XCTAssertLessThan(
                lineCount,
                800,
                "\(file.lastPathComponent) must be < 800 lines (found \(lineCount))"
            )
        }
    }

    func testNotesUsesUnifiedForwardingAndPreservesRS2AndRS4Wiring() throws {
        let notesDir = Self.packageRoot.appendingPathComponent("Sources/Features/Notes")
        let notesFiles = try FileManager.default.contentsOfDirectory(at: notesDir, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        let combinedNotes = try notesFiles.map { try String(contentsOf: $0, encoding: .utf8) }.joined(separator: "\n")

        XCTAssertFalse(
            combinedNotes.contains("extension CutoverGatedGoatCoreClient"),
            "Duplicate CutoverGatedGoatCoreClient Notes forwarding should be collapsed into GoatCoreClientForwarding"
        )
        XCTAssertFalse(
            combinedNotes.contains("extension DeferredLiveGoatCoreClient"),
            "Duplicate DeferredLiveGoatCoreClient Notes forwarding should be collapsed into GoatCoreClientForwarding"
        )
        XCTAssertTrue(
            combinedNotes.contains("extension GoatCoreClientForwarding"),
            "Notes forwarding must unify through GoatCoreClientForwarding"
        )
        XCTAssertTrue(combinedNotes.contains("NativeNotesOutboxBridge"), "RS-2 NotesStoreHandle bridge wiring must remain intact")
        XCTAssertTrue(combinedNotes.contains("GoatNotesOutboxBackend"), "RS-2 outbox backend contract must remain intact")

        let filesSrc = try String(
            contentsOf: Self.packageRoot.appendingPathComponent("Sources/Features/DevTools/LiveGoatCoreClient+FilesAndTerminal.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(filesSrc.contains("registerManagedMediaProxyRoute"), "PAR-03 Range 206 proxy wiring must remain intact")
        XCTAssertTrue(filesSrc.contains("fetchPenMediaIntoDiskCache"), "RS-4 PenMediaDiskCache wiring must remain intact")
        XCTAssertTrue(filesSrc.contains("penHttpFetchToFile"), "RS-4/PAR-03 fetchToSink file streaming must remain intact")
        XCTAssertFalse(filesSrc.contains("pruneTempDirectory"), "Legacy Swift disk eviction must stay deleted")
    }

    // MARK: - 2. Notes Unified Forwarding (Existential Dispatch & Pre/Post Cutover)

    func testNotesForwardingThroughCutoverGatePreservesPreAndPostCutoverSemantics() async throws {
        let preview = PreviewGoatCoreClient()
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: "test.notesslim.cutover.\(UUID().uuidString)",
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData)
        )
        let gated = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: gate)

        // Exercise existential dispatch on both `GoatCoreClientProtocol` and `GoatCoreNotesCalling`.
        let asCore: any GoatCoreClientProtocol = gated
        let asNotes: any GoatCoreNotesCalling = gated

        // Pre-cutover: synchronous capability getters fail closed without triggering startup sync.
        XCTAssertFalse(asCore.canEditNotes)
        XCTAssertFalse(asNotes.canEditNotes)
        XCTAssertNil(asCore.notesOutboxBackend)
        XCTAssertFalse(asCore.allowsEphemeralNotesOutboxFallback)
        XCTAssertFalse(try asCore.isNotesEnvironmentRevoked(environmentID: "studio"))

        // Async calls await cutover, then forward cleanly to underlying PreviewGoatCoreClient.
        let feed = try await asCore.loadNotesFeed(environmentID: "studio")
        XCTAssertTrue(feed.canEdit)
        XCTAssertTrue(feed.notes.contains(where: { $0.path == "standup.md" }))
        XCTAssertTrue(asCore.canEditNotes)
        XCTAssertTrue(asNotes.allowsEphemeralNotesOutboxFallback)

        let doc = try await asNotes.readNote(environmentID: "studio", path: "standup.md")
        XCTAssertEqual(doc.path, "standup.md")

        let outcome = try await asNotes.writeNote(
            environmentID: "studio",
            path: "standup.md",
            body: "# Updated",
            status: .doing,
            baseRevision: doc.revision
        )
        guard case .saved(let saved) = outcome else {
            return XCTFail("Expected .saved outcome after forwarding writeNote")
        }
        XCTAssertEqual(saved.body, "# Updated")

        let targets = try await asCore.loadNoteWorkTargets(environmentID: "studio")
        XCTAssertEqual(targets.hosts.first?.id, "studio")

        let threadRef = try await asNotes.startWorkFromNote(
            environmentID: "studio",
            path: "standup.md",
            targetEnvironmentID: "studio",
            projectID: "proj-goat",
            modelID: "gpt-5.4",
            clientRequestID: "req-slim-1"
        )
        XCTAssertEqual(threadRef.environmentId, "studio")
        XCTAssertTrue(threadRef.threadId.hasPrefix("thr-note-"))

        try await asCore.deleteNote(environmentID: "studio", path: "standup.md", baseRevision: saved.revision)
        do {
            _ = try await asCore.readNote(environmentID: "studio", path: "standup.md")
            XCTFail("Expected deleted note read to fail")
        } catch {
            // Expected after deleteNote forwarded through GoatCoreClientForwarding.
        }
    }

    func testNoteDocumentRemoteJSONRoundtripAndFallbackTitle() {
        let doc = GoatNoteDocument(
            environmentID: "env-hub",
            path: "work/roadmap.md",
            title: "Roadmap",
            body: "# Q1\n\nShip slim modules",
            status: .doing,
            pinned: true,
            revision: "rev-42",
            updatedAt: "2026-12-20T10:00:00Z"
        )
        let json = doc.encodeRemoteNoteJSON()
        let decoded = GoatNoteDocument.decodeRemoteNoteJSON(
            json,
            fallbackEnvironmentID: "fallback",
            fallbackPath: "fallback.md"
        )
        XCTAssertEqual(decoded, doc)

        let minimal = GoatNoteDocument.decodeRemoteNoteJSON(
            #"{"content":"hello"}"#,
            fallbackEnvironmentID: "env-2",
            fallbackPath: "daily/notes.md"
        )
        XCTAssertEqual(minimal?.environmentID, "env-2")
        XCTAssertEqual(minimal?.path, "daily/notes.md")
        XCTAssertEqual(minimal?.title, "notes")
        XCTAssertEqual(minimal?.body, "hello")
        XCTAssertEqual(minimal?.status, .idea)
    }

    // MARK: - 3. FilesAndTerminal Routing & Streaming Behavior

    func testParseRemoteThreadIDHandlesValidPercentEncodedAndMalformedInputs() {
        let valid = LiveGoatCoreClient.parseRemoteThreadID("goat2-remote:node%20a:thr-123")
        XCTAssertEqual(valid?.nodeID, "node a")
        XCTAssertEqual(valid?.rawThreadID, "thr-123")

        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("thr-local"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("goat2-remote:onlynode"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("goat2-remote::thr-1"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadID("goat2-remote:node:"))
    }

    private final class StubSuspensionTaskRunner: SuspensionBackgroundTaskRunner, Sendable {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { nil }
        func end(_ taskID: Int) {}
    }

    func testDeferredLiveClientForwardsNotesThroughUnifiedProtocolWithoutEagerBoot() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("notesslim-deferred-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let bridgeCreations = OSAllocatedUnfairLock<Int>(initialState: 0)
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: protectedData,
            taskRunner: StubSuspensionTaskRunner(),
            keychainBackend: InMemoryKeychainBackend(),
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in
                bridgeCreations.withLock { $0 += 1 }
                return FakeNativeClientBridge()
            }
        )
        let deferred = DeferredLiveGoatCoreClient(bootstrap: bootstrap)
        let asCore: any GoatCoreClientProtocol = deferred
        let asNotes: any GoatCoreNotesCalling = deferred

        // Pre-cutover synchronous getters never eagerly boot LiveGoatCoreClient.
        XCTAssertNil(deferred.resolvedClientIfReady())
        XCTAssertFalse(asCore.canEditNotes)
        XCTAssertFalse(asNotes.canEditNotes)
        XCTAssertNil(asCore.notesOutboxBackend)
        XCTAssertFalse(asCore.allowsEphemeralNotesOutboxFallback)
        XCTAssertFalse(try asCore.isNotesEnvironmentRevoked(environmentID: "studio"))
        XCTAssertEqual(bridgeCreations.withLock { $0 }, 0)

        // Complete cutover so DeferredLiveGoatCoreClient can lazily resolve the live client on async call.
        _ = await bootstrap.cutoverGate.awaitMigration(waitForUnlock: false)
        do {
            _ = try await asNotes.loadNotesFeed(environmentID: "studio")
            XCTFail("Expected unconnected environment error from resolved LiveGoatCoreClient")
        } catch {
            // Async forwarding triggered lazy resolution and reached LiveGoatCoreClient.
            XCTAssertEqual(bridgeCreations.withLock { $0 }, 1)
            XCTAssertNotNil(deferred.resolvedClientIfReady())
        }
    }

    func testCommitOpenedTerminalSessionPreservesWireThreadFilteringAcrossOpenAndScript() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-term",
                nodeID: "node-term",
                displayName: "Term Mac",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: [],
                direct: [],
                hostAddress: "",
                routeKindRaw: "tailscale_direct"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: "env-term",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": "env-term",
                "nodeId": "node-term",
                "label": "Term Mac",
                "platform": "darwin",
                "scopes": ["terminal:read", "terminal:operate"],
            ])
        )
        bridge.rpcResponder = { method, paramsJSON in
            XCTAssertEqual(method, "terminal_open")
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let tid = (params?["threadId"] as? String) ?? "thr-x"
            let termID = tid == "thr-a" ? "term-a" : "term-b"
            return (true, #"{"terminal":{"terminalId":"\#(termID)","threadId":"\#(tid)","cwd":"/repo","live":true,"cols":80,"rows":24}}"#, nil)
        }

        let snapA = try await client.openTerminal(
            environmentID: "env-term",
            threadID: "thr-a",
            terminalID: "term-a",
            cwd: "/repo",
            initialInput: nil
        )
        XCTAssertEqual(snapA.sessions.map(\.sessionID), ["term-a"])

        let snapB = try await client.openTerminal(
            environmentID: "env-term",
            threadID: "thr-b",
            terminalID: "term-b",
            cwd: "/repo",
            initialInput: nil
        )
        // openTerminal filters by wireThreadID, so thr-b snapshot only contains term-b.
        XCTAssertEqual(snapB.sessions.map(\.sessionID), ["term-b"])
        XCTAssertEqual(snapB.activeSessionID, "term-b")
    }

    // MARK: - 4. GoatL10n Decomposition Parity & Korean Typography Rules

    func testGoatL10nKeysDefaultsLocaleResolutionAndKoreanTypography() {
        XCTAssertEqual(GoatSupportedLocale.allCases.count, 9)
        XCTAssertEqual(GoatL10nKey.allCases.count, 379)

        for key in GoatL10nKey.allCases {
            let trimmed = key.defaultValue.trimmingCharacters(in: .whitespacesAndNewlines)
            XCTAssertFalse(trimmed.isEmpty, "Empty defaultValue for \(key.rawValue)")
            XCTAssertNotEqual(trimmed, key.rawValue, "defaultValue must not echo raw key \(key.rawValue)")
        }

        // Traditional Chinese tags must not match Simplified `zh` catalog.
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["zh-Hant-TW"]).identifier, "en")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["zh-Hans-CN"]).identifier, "zh")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["pt-BR"]).identifier, "pt-BR")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "ko", systemLocales: ["en-US"]).identifier, "ko")

        let ko = Locale(identifier: "ko_KR")
        let en = Locale(identifier: "en_US")
        XCTAssertEqual(GoatL10n.clampedFontSize(9), 12)
        XCTAssertEqual(GoatL10n.numericFontWeight(for: .medium, locale: ko), 600)
        XCTAssertEqual(GoatL10n.numericFontWeight(for: .medium, locale: en), 500)
        XCTAssertEqual(GoatL10n.tracking(for: 0.5, locale: ko), 0)
        XCTAssertEqual(GoatL10n.tracking(for: 0.5, locale: en), 0.5)
    }
}
