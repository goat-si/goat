import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class WaveArchIOSMig0708Tests: XCTestCase {

    // MARK: - 1. FilesStoreHandle Bridge (`MIG-07`)

    func testFilesStoreBridgeTreePreviewSliceSearchAndInvalidate() {
        let store = RustFilesStoreBridge(maxPreviewBytes: 64 * 1024, maxSliceLines: 2)
        let rootEntries = store.setDirectoryEntries(dirPath: "", entries: [
            FileTreeEntryItem(path: "Sources", name: "Sources", kind: .directory, depth: 0, sizeBytes: nil, ignored: false, expanded: false, loaded: false),
            FileTreeEntryItem(path: "README.md", name: "README.md", kind: .file, depth: 0, sizeBytes: 120, ignored: false, expanded: false, loaded: true),
        ])
        XCTAssertEqual(rootEntries.map(\.path), ["Sources", "README.md"])

        XCTAssertTrue(store.setDirExpanded(dirPath: "Sources", expanded: true))
        _ = store.setDirectoryEntries(dirPath: "Sources", entries: [
            FileTreeEntryItem(path: "Sources/App.swift", name: "App.swift", kind: .file, depth: 1, sizeBytes: 42, ignored: false, expanded: false, loaded: true),
        ])
        XCTAssertTrue(store.visibleTree().contains(where: { $0.path == "Sources/App.swift" }))

        let meta = store.cacheFilePreview(path: "Sources/App.swift", content: "line1\nline2\nline3\n", isBinary: false, totalBytes: 18)
        XCTAssertEqual(meta?.totalLines, 3)

        let slice = store.sliceFileLines(path: "Sources/App.swift", startLine: 1, endLine: 2)
        XCTAssertEqual(slice?.lines.map(\.text), ["line1", "line2"])
        XCTAssertEqual(slice?.hasMore, true)

        let matches = store.searchFiles(query: "App.swift", limit: 10)
        XCTAssertEqual(matches.first?.path, "Sources/App.swift")

        XCTAssertTrue(store.invalidatePath("Sources/App.swift"))
        XCTAssertNil(store.sliceFileLines(path: "Sources/App.swift", startLine: 1, endLine: 2))
        store.clear()
        XCTAssertTrue(store.visibleTree().isEmpty)
    }

    // MARK: - 2. TerminalStoreHandle Bridge (`MIG-07`)

    func testTerminalStoreBridgeSessionResizeReconnectAndExit() {
        let store = RustTerminalStoreBridge(resizeDebounceMs: 120)
        let session = TerminalSessionItem(
            sessionID: "term-1",
            environmentID: "env-1",
            threadID: "thr-1",
            cwd: "/tmp",
            status: .running,
            exitCode: nil,
            dimensions: TerminalDimensions(cols: 80, rows: 24),
            metadata: TerminalMetadata(title: "zsh", scrollbackLines: 0, scrollbackLimit: 1000, altScreen: false, bellCount: 0, lastOutputAtMs: nil),
            reconnectGeneration: 1,
            cursor: TerminalCursor(epoch: 1, byteOffset: 0),
            outputLines: []
        )
        store.upsertSession(session)
        store.setActiveSession("term-1")
        XCTAssertEqual(store.activeSessionID(), "term-1")

        let outcome = store.requestResize(sessionID: "term-1", cols: 100, rows: 32, nowMs: 1_000)
        XCTAssertEqual(outcome, .debounced(flushAtMs: 1_120))
        XCTAssertTrue(store.flushDueResizes(nowMs: 1_050).isEmpty)
        let commits = store.flushDueResizes(nowMs: 1_120)
        XCTAssertEqual(commits.count, 1)
        XCTAssertEqual(commits.first?.dimensions, TerminalDimensions(cols: 100, rows: 32))

        XCTAssertEqual(store.beginReconnect(sessionID: "term-1", newGeneration: 2), 2)
        let resumed = store.completeReconnect(sessionID: "term-1", generation: 2, cursor: TerminalCursor(epoch: 2, byteOffset: 512))
        XCTAssertEqual(resumed?.status, .running)
        XCTAssertEqual(resumed?.cursor.byteOffset, 512)

        store.markExited(sessionID: "term-1", generation: 2, exitCode: 0)
        XCTAssertEqual(store.session(sessionID: "term-1")?.status, .exited)
        XCTAssertTrue(store.closeSession(sessionID: "term-1"))
    }

    // MARK: - 3. LiveViewStoreHandle Bridge (`MIG-07`)

    func testLiveViewStoreBridgeCurtainTelemetryLeaseAndInputClamping() {
        let store = RustLiveViewStoreBridge(environmentID: "env-1")
        let opened = store.openSession(
            sessionID: "lv-1",
            targetKind: .browserTab,
            targetID: "tab-1",
            accessMode: .control
        )
        XCTAssertTrue(opened)
        store.setSessionStatus(sessionID: "lv-1", status: .streaming)

        let first = store.ingestFrameTelemetry(
            sessionID: "lv-1",
            seq: 5,
            frameWidth: 1280, frameHeight: 720,
            viewportWidth: 1280, viewportHeight: 720,
            capturedAtMs: 1_000, ageMs: 12, curtainEngaged: false
        )
        XCTAssertEqual(first?.lastFrameSeq, 5)
        // Monotonicity: stale seq <= 5 is rejected.
        let stale = store.ingestFrameTelemetry(
            sessionID: "lv-1",
            seq: 4,
            frameWidth: 1280, frameHeight: 720,
            viewportWidth: 1280, viewportHeight: 720,
            capturedAtMs: 1_010, ageMs: 10, curtainEngaged: false
        )
        XCTAssertNil(stale)

        // The linked core calls the client holding the lease the local operator.
        XCTAssertNil(store.prepareTapInput(sessionID: "lv-1", x: 100, y: 100, nowMs: 1_020))

        #if canImport(GoatClientCore)
        let holder = RustLiveViewLeaseHolder.localOperator
        #else
        let holder = RustLiveViewLeaseHolder.remoteViewer
        #endif
        store.applyControlLease(sessionID: "lv-1", holder: holder, leaseID: "lease-1", grantedAtMs: 1_000, expiresAtMs: 60_000)
        let clamped = store.prepareTapInput(sessionID: "lv-1", x: 9999, y: -20, nowMs: 1_050)
        XCTAssertNotNil(clamped)
        XCTAssertEqual(clamped?.x, 1280)
        XCTAssertEqual(clamped?.y, 0)
        XCTAssertEqual(clamped?.wasClamped, true)

        // Engaging privacy curtain blocks input immediately.
        store.setPrivacyCurtain(sessionID: "lv-1", engagedReason: .secureField)
        XCTAssertNil(store.prepareTapInput(sessionID: "lv-1", x: 100, y: 100, nowMs: 1_060))
        XCTAssertTrue(store.closeSession(sessionID: "lv-1"))
    }

    // MARK: - 4. BotSessionStoreHandle Bridge (`MIG-08`)

    func testBotSessionStoreBridgeRosterSyncRoutinesApprovalsAndClosedSchemaFrames() throws {
        let store = RustBotSessionStoreBridge()
        XCTAssertEqual(store.schemaVersion, 1)

        store.setHostState(
            environmentID: "env-studio",
            machineLabel: "Mac Studio",
            isOnline: true,
            canOperate: true,
            canManageRoutines: true
        )
        XCTAssertTrue(store.isBotsSyncing(scopeKey: "__all__"))

        let hydrated = store.hydrateHotShellBots(
            scopeKey: "__all__",
            bots: [
                BotRosterItem(
                    id: "host:env-studio::goat",
                    name: "GOAT",
                    roleSummary: "Main bot",
                    machineID: "env-studio",
                    activityState: .idle,
                    needsYou: false,
                    unreadCount: 0,
                    activeThreadID: "thr-goat",
                    isOwnedAgent: true,
                    face: BotFaceDescriptor(
                        shape: "circle",
                        color: "#ff5500",
                        isGoat: true,
                        imageURL: "/api/bots/avatars/1",
                        imageCrop: "0,0,1,1"
                    )
                ),
            ],
            nowMs: 1_700_000_000_000
        )
        XCTAssertEqual(hydrated, 1)

        // Early card_changed MUST NOT clear syncing or wipe cached bots (IMG_3526).
        _ = store.ingestHostFrameJSON(
            environmentID: "env-studio",
            rawFrameJSON: #"{"type":"card_changed","card":{"threadId":"thr-goat","botId":"goat","isRunning":true}}"#,
            nowMs: 1_700_000_000_050
        )
        XCTAssertTrue(store.isBotsSyncing(scopeKey: "__all__"))

        // Live bot_changed + cards_caught_up seals syncing cleanly.
        _ = store.ingestHostFrameJSON(
            environmentID: "env-studio",
            rawFrameJSON: #"{"type":"bot_changed","bot":{"botId":"goat","name":"GOAT Live","role":"main","sessionThreadId":"thr-goat"}}"#,
            nowMs: 1_700_000_000_100
        )
        _ = store.ingestHostFrameJSON(
            environmentID: "env-studio",
            rawFrameJSON: #"{"type":"cards_caught_up"}"#,
            nowMs: 1_700_000_000_120
        )
        XCTAssertFalse(store.isBotsSyncing(scopeKey: "env-studio"))

        // Closed-schema frame building refuses closing primary session thread.
        XCTAssertThrowsError(try store.buildBotChatTabParamsJSON(
            reqID: "r1",
            clientRequestID: "c1",
            botID: "goat",
            op: "close",
            threadID: "thr-goat",
            sessionThreadID: "thr-goat"
        ))

        let openParams = try store.buildBotChatTabParamsJSON(
            reqID: "r2",
            clientRequestID: "c2",
            botID: "goat",
            op: "open",
            threadID: nil,
            sessionThreadID: nil
        )
        XCTAssertTrue(openParams.contains("\"botId\":\"goat\""))
        XCTAssertTrue(openParams.contains("\"op\":\"open\""))
    }

    // MARK: - 5. LiveVoiceSessionHandle Bridge (`PAR-01` / `MIG-08`)

    func testLiveVoiceSessionBridgeCatalogKeyUrlGuardsAndLifecycle() throws {
        let bridge = RustLiveVoiceSessionBridge(environmentID: "env-voice-1")
        XCTAssertEqual(bridge.schemaVersion, 1)

        let catalog = bridge.byokProviderCatalog()
        XCTAssertFalse(catalog.consumerOauthProxyingAllowed)
        XCTAssertEqual(catalog.providers.count, 4)

        // Valid explicit API key passes without echoing secret.
        let secret = "sk-proj-1234567890abcdefghij"
        let validMeta = try bridge.validateByokKey(provider: .openai, rawApiKey: secret)
        XCTAssertEqual(validMeta.officialHost, "api.openai.com")
        XCTAssertEqual(validMeta.authHeaderName, "authorization")
        XCTAssertFalse(validMeta.officialHost.contains(secret))

        // Consumer OAuth JWT rejected without echoing token.
        let jwt = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue12345"
        XCTAssertThrowsError(try bridge.validateByokKey(provider: .openai, rawApiKey: jwt)) { err in
            XCTAssertFalse(err.localizedDescription.contains(jwt))
        }

        // Official URL guard accepts pinned host & rejects lookalike or insecure HTTP.
        XCTAssertEqual(
            try bridge.validateProviderURL(provider: .xai, url: "wss://api.x.ai/v1/realtime"),
            "wss://api.x.ai/v1/realtime"
        )
        XCTAssertThrowsError(try bridge.validateProviderURL(provider: .xai, url: "wss://api.x.ai.evil.com/v1/realtime"))
        XCTAssertThrowsError(try bridge.validateProviderURL(provider: .openai, url: "http://api.openai.com/v1/realtime"))

        // Legacy route normalization matches Rust contract.
        XCTAssertEqual(
            try bridge.normalizeLiveV2RoutePath("/api/voice/live-v2/sessions"),
            "/api/speech/live/v2/sessions"
        )

        // Session lifecycle: begin -> connected -> barge-in -> background immediate teardown.
        try bridge.beginConnect(targetRef: "thread:thr_1", provider: .gemini, voice: "Kore")
        XCTAssertEqual(bridge.currentState, .connecting)
        let started = LiveVoiceV2Started(
            sessionID: "sess-1",
            epoch: "ep-1",
            scopeRevision: 1,
            acceptedFeatures: LiveVoiceV2Features(
                canType: true,
                canSaveSummary: false,
                workScopes: [.thread],
                playbackFeedback: true,
                observations: []
            ),
            media: .geminiPcm(format: .pcm16, sampleRateHz: 16_000),
            expiresAt: 1_900_000_000_000
        )
        try bridge.applySessionStarted(started)
        try bridge.markMediaConnected()
        XCTAssertEqual(bridge.currentState, .listening)

        let bgOutcome = bridge.onAppBackgrounded()
        XCTAssertEqual(bgOutcome.state, .ended)
        XCTAssertTrue(bgOutcome.teardownMicrophone)
    }

    // MARK: - 6. C-Gate Round 1 Regression Proofs

    func testFrameStoreClearEnvironmentMarksBotSessionStoreOffline() {
        let frameStore = LiveGoatCoreClientBotSettingsStore()
        frameStore.sessionStore.setHostState(
            environmentID: "env-drop",
            machineLabel: "MacBook",
            isOnline: true,
            canOperate: true,
            canManageRoutines: true
        )
        XCTAssertTrue(frameStore.sessionStore.isBotsSyncing(scopeKey: "env-drop"))

        frameStore.clearEnvironment("env-drop")
        XCTAssertFalse(frameStore.sessionStore.isBotsSyncing(scopeKey: "env-drop"))
    }

    @MainActor
    func testTerminalViewModelDisconnectAdvancesReconnectGenerationMonotonically() async {
        let client = PreviewGoatCoreClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.loadRoute()

        let initialGeneration = vm.activeSession?.reconnectGeneration ?? 0
        XCTAssertGreaterThan(initialGeneration, 0)

        vm.applyLiveLifecycleEvent(.transportDisconnected)
        XCTAssertEqual(vm.activeSession?.status, TerminalStatus.reconnecting)
        XCTAssertEqual(vm.activeSession?.reconnectGeneration, initialGeneration + 1)

        vm.applyLiveLifecycleEvent(.resumed(cursor: TerminalCursor(epoch: 2, byteOffset: 42), resumed: true))
        XCTAssertEqual(vm.activeSession?.status, TerminalStatus.running)
        XCTAssertEqual(vm.activeSession?.reconnectGeneration, initialGeneration + 1)
        XCTAssertEqual(vm.activeSession?.cursor, TerminalCursor(epoch: 2, byteOffset: 42))
    }
}
