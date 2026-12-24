import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused structural & P0 invariant regression tests for `Wave-Arch-iOS-CoreSlim`:
/// 1. Enforces the strict `< 800` line ceiling across ALL files in `Sources/Core/{RPC,Transport,FFI}/**`.
/// 2. Enforces `#if canImport(GoatClientCore)` import hygiene so split files never break iOS UniFFI builds.
/// 3. Exercises every Build 7/8/9 P0 invariant and decomposed store/broker/coordinator boundary.
final class WaveArchIOSCoreSlimTests: XCTestCase {
    private static let maxCoreFileLines = 800

    private func coreRootURL() -> URL {
        // Tests/GoatMobileiOSTests/WaveArchIOSCoreSlimTests.swift -> apps/mobile-ios/Sources/Core
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Core", isDirectory: true)
    }

    private func ownedCoreSwiftFiles() throws -> [URL] {
        let root = coreRootURL()
        let subdirs = ["RPC", "Transport", "FFI"]
        var files: [URL] = []
        let fm = FileManager.default
        for subdir in subdirs {
            let dirURL = root.appendingPathComponent(subdir, isDirectory: true)
            guard let enumerator = fm.enumerator(
                at: dirURL,
                includingPropertiesForKeys: [.isRegularFileKey],
                options: [.skipsHiddenFiles]
            ) else {
                continue
            }
            for case let fileURL as URL in enumerator where fileURL.pathExtension == "swift" {
                files.append(fileURL)
            }
        }
        return files.sorted { $0.path < $1.path }
    }

    // MARK: - Structural Ceiling (< 800L) & UniFFI Import Hygiene

    func testAllCoreRPCTransportAndFFIFilesAreStrictlyUnder800Lines() throws {
        let files = try ownedCoreSwiftFiles()
        XCTAssertGreaterThanOrEqual(files.count, 20, "Expected Core/{RPC,Transport,FFI} Swift sources to be discovered")
        var offenders: [String] = []
        for fileURL in files {
            let content = try String(contentsOf: fileURL, encoding: .utf8)
            let lineCount = content.split(separator: "\n", omittingEmptySubsequences: false).count
            // Account for trailing newline like `wc -l`
            let wcLines = content.hasSuffix("\n") ? max(0, lineCount - 1) : lineCount
            if wcLines >= Self.maxCoreFileLines {
                let relPath = fileURL.path.components(separatedBy: "Sources/Core/").last ?? fileURL.lastPathComponent
                offenders.append("\(relPath): \(wcLines)L (must be < \(Self.maxCoreFileLines)L)")
            }
        }
        XCTAssertTrue(
            offenders.isEmpty,
            "Oversized Core/{RPC,Transport,FFI} files violate the < 800L ceiling:\n" + offenders.joined(separator: "\n")
        )
    }

    func testEveryCoreFileUsingCanImportGoatClientCoreImportsItAtTop() throws {
        let files = try ownedCoreSwiftFiles()
        var missingImport: [String] = []
        for fileURL in files {
            let content = try String(contentsOf: fileURL, encoding: .utf8)
            guard content.contains("canImport(GoatClientCore)") else { continue }
            if !content.contains("import GoatClientCore") {
                let relPath = fileURL.path.components(separatedBy: "Sources/Core/").last ?? fileURL.lastPathComponent
                missingImport.append(relPath)
            }
        }
        XCTAssertTrue(
            missingImport.isEmpty,
            "Files referencing #if canImport(GoatClientCore) must import GoatClientCore: \(missingImport)"
        )
    }

    // MARK: - Build 7/8/9 P0 Invariants Across Decomposed Modules

    func testDecomposedInboundDispatchPreservesDualLaneAndSocketFence() {
        let dispatcher = UniFFINativeClientBridge.InboundFrameDispatcher(labelPrefix: "si.goat.tests.coreslim.dispatch")
        XCTAssertEqual(dispatcher.urgentQueue.qos, .userInitiated)
        XCTAssertEqual(dispatcher.bulkQueue.qos, .utility)

        typealias Classifier = UniFFINativeClientBridge.InboundFrameLaneClassifier
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"ping"}"#), .ping)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"command_result","reqId":"r-1","ok":true}"#), .urgent)
        XCTAssertEqual(Classifier.classify(rawJSON: #"{"type":"card_changed","card":{"id":"t-1","meta":{"type":"ping"}}}"#), .bulk)

        var fence = UniFFINativeClientBridge.SocketFenceTracker(maxTrackedClosedSockets: 8)
        fence.recordOpen(environmentID: "env-1", socketID: "sock-1", epoch: 1, allowReopenFromClosed: true)
        XCTAssertFalse(fence.isStale(environmentID: "env-1", socketID: "sock-1", epoch: 1))
        fence.markClosed(environmentID: nil, socketID: "sock-1")
        XCTAssertTrue(fence.isStale(environmentID: "env-1", socketID: "sock-1", epoch: 1))
    }

    func testDecomposedHostRpcCoordinatorAndWireRoutingPreserveContracts() throws {
        let coordinator = LiveHostRpcSessionCoordinator(maxPendingPerEnv: 2)
        let first = try coordinator.attachSocket(environmentID: "env-1", socketID: "sock-a")
        XCTAssertEqual(first.attachmentEpoch, 1)
        XCTAssertNil(first.previousSocketID)

        let req1 = try coordinator.beginPendingRequest(
            environmentID: "env-1",
            socketID: "sock-a",
            method: "read_page",
            paramsJSON: "{}"
        )
        let req2 = try coordinator.beginPendingRequest(
            environmentID: "env-1",
            socketID: "sock-a",
            method: "artifact_list",
            paramsJSON: "{}"
        )
        XCTAssertThrowsError(
            try coordinator.beginPendingRequest(
                environmentID: "env-1",
                socketID: "sock-a",
                method: "list_bots",
                paramsJSON: "{}"
            )
        )
        coordinator.completePendingRequest(environmentID: "env-1", requestID: req1)
        coordinator.completePendingRequest(environmentID: "env-1", requestID: req2)

        _ = try coordinator.registerSubscription(
            scopeID: "\(LiveHostRpcSessionCoordinator.initialHostScopePrefix)env-1",
            environmentID: "env-1",
            socketID: "sock-a",
            topic: "subscribe_cards",
            paramsJSON: nil
        )
        let second = try coordinator.attachSocket(environmentID: "env-1", socketID: "sock-b")
        XCTAssertEqual(second.previousSocketID, "sock-a")
        let replayed = try coordinator.replaySubscriptionsForEnvironment(environmentID: "env-1", socketID: "sock-b")
        XCTAssertEqual(replayed.map(\.topic), ["subscribe_cards"])

        let paired = [MobileWirePairedHost(environmentID: "env-mac", penNodeID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", displayName: "Mac")]
        let target = try MobileWireRoutingBridge.resolveWireMachineRef(targetEnvID: "env-mac", pairedHosts: paired)
        XCTAssertEqual(target.nodeID, "env-mac")
        XCTAssertEqual(target.name, "Mac")
    }

    func testDecomposedBrokersCatalogAndRFC3339ProjectionsStayConsistent() {
        let store = LiveTerminalSessionStore()
        let encodedID = LiveTerminalSessionID.encode(environmentID: "env-1", remoteNodeID: nil, rawTerminalID: "term-1")
        let item = TerminalSessionItem(
            sessionID: encodedID,
            environmentID: "env-1",
            threadID: "env-1::thr-1",
            cwd: "/tmp",
            status: .running,
            metadata: TerminalMetadata(title: "Shell", scrollbackLines: 0)
        )
        store.upsert(LiveStoredTerminalSession(
            transportEnvironmentID: "env-1",
            remoteMachine: nil,
            wireThreadID: "thr-1",
            fullThreadID: "env-1::thr-1",
            rawTerminalID: "term-1",
            item: item
        ))
        XCTAssertEqual(store.lookup(sessionID: encodedID)?.rawTerminalID, "term-1")

        let catalog = LiveHostCatalogStore()
        let fold = LiveThreadCardFoldMetadata.parse(
            from: ["parent": ["threadId": "thr-parent"], "children": ["running": 2, "total": 5]],
            catalog: catalog
        )
        XCTAssertEqual(fold.parentThreadID, "thr-parent")
        XCTAssertEqual(fold.childCounts.running, 2)

        let baseDate = Date(timeIntervalSince1970: 1_766_245_981)
        let snoozed = LiveGoatCoreClientProjections.snoozedUntilRFC3339(durationLabel: "30m", now: baseDate)
        XCTAssertEqual(snoozed, "2025-12-20T16:23:01Z")
        XCTAssertNotNil(RFC3339FastParser.parseEpochMs("2026-12-20T15:53:01.123456Z"))
    }

    func testDedicatedReconnectQueueAndCoalesceDefaultsPreservedOnLiveClient() {
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests.coreslim",
            displayName: "GOAT CoreSlim Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests.coreslim",
            appGroupIdentifier: "group.si.goat.tests.coreslim",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let client = LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(),
            identity: identity,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore(fileURL: nil)
        )
        XCTAssertEqual(client.reconnectQueue.label, "si.goat.native.live-client.reconnect")
        XCTAssertEqual(client.workspaceBurstCoalesceNanoseconds, 250_000_000)
        XCTAssertEqual(LiveGoatCoreClient.offlineShellSummaryTTLSeconds, 5.0)
        XCTAssertEqual(LiveGoatCoreClient.maxConcurrentBotRefreshes, 3)
    }
}
