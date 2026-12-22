import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF2MachinesAndBotsTests: XCTestCase {
    private static func buildSamplePenQrV2Base64URL(
        nodeByte: UInt8,
        pubByte: UInt8,
        relay: String = "wss://158-180-76-7.sslip.io",
        directIPv4: [UInt8] = [100, 64, 1, 9],
        directPort: UInt16 = 47021,
        expiresAt: UInt32 = UInt32(Date().timeIntervalSince1970) + 600
    ) -> String {
        var bytes: [UInt8] = [2] // v2
        bytes.append(contentsOf: Array(repeating: nodeByte, count: 16))
        bytes.append(contentsOf: Array(repeating: pubByte, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(1)
        bytes.append(4)
        bytes.append(contentsOf: directIPv4)
        bytes.append(UInt8((directPort >> 8) & 0xFF))
        bytes.append(UInt8(directPort & 0xFF))
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private static func pairAndConnect(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        nodeByte: UInt8,
        pubByte: UInt8
    ) async throws -> (machine: MachineSummary, socketID: String) {
        bridge.pairHttpResponder = { method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: #"{"pending":true}"#)
            }
            return PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-\#(environmentID)","environmentId":"\#(environmentID)","label":"\#(label)"}"#
            )
        }
        let qr = "goat2://pair?pen=\(Self.buildSamplePenQrV2Base64URL(nodeByte: nodeByte, pubByte: pubByte))"
        let machine = try await client.pairMachine(input: .pairingURI(qr))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) })?.socketID)
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: sock,
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(environmentID)","label":"\#(label)","trustLevel":"owner","scopes":["orchestration:read","orchestration:operate","settings:write"]}"#
        )
        await client.waitForDrainIdle()
        return (machine, sock)
    }

    // MARK: - Bug 1a: Fleet peers in WorkspaceSnapshot, fleet_summary / fleet_delta, and routing

    func testFleetSnapshotMergesRemotePeersIntoWorkspaceSnapshotAndDedupesPairedHost() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" { return (false, nil, "local_ui_only") }
            return (true, #"{"ok":true}"#, nil)
        }

        let (_, hubSock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-hub", label: "MacBook Pro", nodeByte: 0x11, pubByte: 0x21
        )
        let (_, directSock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-direct", label: "Direct Mac Mini", nodeByte: 0x12, pubByte: 0x22
        )
        _ = directSock
        let directNodeID = try XCTUnwrap(store.loadPairedMachines().first(where: { $0.environmentID == "env-direct" })?.nodeID)

        // Connecting subscribes to the compact fleet summary only. The full fleet loads when Hub devices opens.
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.environmentID == "env-hub" && $0.topic == "subscribe_fleet_summary" }))
        XCTAssertFalse(bridge.subscribedTopics.contains(where: { $0.topic == "subscribe_fleet" }))
        let hubNodes = await LiveSettingsHubNodesService(client: client) { [] }
        _ = try await hubNodes.loadSnapshot(hubID: "env-hub", hubLabel: "MacBook Pro", hubConnected: true)
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.environmentID == "env-hub" && $0.topic == "subscribe_fleet" }))

        let fleetJSON = """
        {
          "type": "fleet",
          "subId": "sub-fleet",
          "snapshot": {
            "home": { "nodeId": "node-hub" },
            "machines": [
              {
                "status": {
                  "machine": { "nodeId": "node-hub", "name": "MacBook Pro" },
                  "state": "online",
                  "enabled": true
                },
                "work": { "running": 1, "attention": 0, "agents": [] }
              },
              {
                "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "status": {
                  "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                  "state": "online",
                  "path": "direct",
                  "directRoute": "tailscale",
                  "enabled": true,
                  "link": { "state": "connected" }
                },
                "work": {
                  "running": 2,
                  "attention": 1,
                  "agents": [],
                  "counters": { "storeEpoch": "e1", "counterSeq": 5, "running": 2, "attention": 1, "completed": 4, "completedUnread": 1, "failed": 0, "total": 7 }
                }
              },
              {
                "penNodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb",
                "status": {
                  "machine": { "nodeId": "node-linux", "name": "Linux Server" },
                  "state": "offline",
                  "enabled": true,
                  "link": { "state": "disconnected" }
                }
              },
              {
                "penNodeId": "cccccccccccccccccccccccccc",
                "status": {
                  "machine": { "nodeId": "node-hidden", "name": "Hidden Box" },
                  "state": "online",
                  "enabled": true,
                  "hidden": true,
                  "link": { "state": "connected" }
                }
              },
              {
                "penNodeId": "dddddddddddddddddddddddddd",
                "status": {
                  "machine": { "nodeId": "\(directNodeID)", "name": "Direct Mac Mini" },
                  "state": "online",
                  "enabled": true,
                  "link": { "state": "connected" }
                }
              }
            ]
          }
        }
        """
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: hubSock, rawJSON: fleetJSON)
        await client.waitForDrainIdle()

        let snapshot = try await client.loadWorkspaceSnapshot()
        let ids = snapshot.machines.map(\.id)
        XCTAssertTrue(ids.contains("env-hub"), "Directly paired hub must be present")
        XCTAssertTrue(ids.contains("env-direct"), "Directly paired 2nd machine must be present")
        XCTAssertTrue(ids.contains("node-studio"), "Online fleet peer must be merged into WorkspaceSnapshot.machines")
        XCTAssertTrue(ids.contains("node-linux"), "Offline fleet peer must be merged into WorkspaceSnapshot.machines")
        XCTAssertFalse(ids.contains("node-hidden"), "Hidden fleet peer must be excluded")
        XCTAssertFalse(ids.contains(directNodeID), "Fleet peer matching a directly paired machine's nodeID must be deduped")
        XCTAssertEqual(snapshot.machines.count, 4, "Expected 2 directly paired + 2 unique visible fleet peers")

        let studio = try XCTUnwrap(snapshot.machines.first(where: { $0.id == "node-studio" }))
        XCTAssertEqual(studio.name, "Mac Studio")
        XCTAssertEqual(studio.status, .online)
        XCTAssertEqual(studio.routeKind, .tailscaleDirect)
        XCTAssertEqual(studio.runningCount, 2)
        XCTAssertEqual(studio.waitingCount, 1)
        XCTAssertEqual(studio.activeThreadCount, 7)

        let linux = try XCTUnwrap(snapshot.machines.first(where: { $0.id == "node-linux" }))
        XCTAssertEqual(linux.status, .offline)

        // FleetMachineSummary.fleet must preserve host waiting/running counts on fleet peers.
        let fleetRows = FleetMachineSummary.fleet(from: snapshot.machines, threads: snapshot.threads)
        let studioRow = try XCTUnwrap(fleetRows.first(where: { $0.environmentId == "node-studio" }))
        XCTAssertEqual(studioRow.waitingCount, 1)
        XCTAssertEqual(studioRow.runningCount, 2)

        // Selecting a fleet peer must succeed and make it activeMachine.
        let selectedSnap = try await client.selectMachine(id: "node-studio")
        XCTAssertEqual(selectedSnap.activeMachine?.id, "node-studio")

        // NewTask context must also include all machines without duplicates and route studio through env-hub.
        let newTaskCtx = try await client.loadNewTaskContext()
        XCTAssertEqual(Set(newTaskCtx.environments.map(\.id)), Set(["env-hub", "env-direct", "node-studio", "node-linux"]))
        let fleetTarget = try XCTUnwrap(client.fleetTarget(environmentId: "node-studio"))
        XCTAssertEqual(fleetTarget.transportEnvironmentId, "env-hub")
        XCTAssertEqual(fleetTarget.environmentId, "node-studio")
    }

    func testFleetSummaryAndFleetDeltaUpdateCountsMembershipAndIgnoreStaleSeq() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" { return (false, nil, "local_ui_only") }
            return (true, #"{"ok":true}"#, nil)
        }

        let (_, hubSock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-hub", label: "Hub Mac", nodeByte: 0x15, pubByte: 0x25
        )
        let hubNodeID = try XCTUnwrap(store.loadPairedMachines().first?.nodeID)

        // Initial HostFrame::FleetSummary (seq 1)
        let summaryJSON = """
        {
          "type": "fleet_summary",
          "subId": "fs-1",
          "seq": 1,
          "alertCount": 0,
          "homeNodeId": "\(hubNodeID)",
          "machines": [
            { "machine": { "nodeId": "\(hubNodeID)", "name": "Hub Mac" }, "state": "online", "running": 1, "waiting": 0, "threads": 1 },
            { "machine": { "nodeId": "node-studio", "name": "Mac Studio" }, "state": "online", "path": "direct", "running": 1, "waiting": 0, "threads": 3 },
            { "machine": { "nodeId": "node-mini", "name": "Mac Mini" }, "state": "offline", "running": 0, "waiting": 0, "threads": 0 }
          ]
        }
        """
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: hubSock, rawJSON: summaryJSON)
        await client.waitForDrainIdle()

        var snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(Set(snap.machines.map(\.id)), Set(["env-hub", "node-studio", "node-mini"]))
        XCTAssertEqual(snap.machines.first(where: { $0.id == "node-studio" })?.runningCount, 1)

        // Incremental HostFrame::FleetDelta (seq 2): update studio, remove mini, add cloud
        let deltaJSON = """
        {
          "type": "fleet_delta",
          "subId": "fs-1",
          "seq": 2,
          "updated": [
            { "machine": { "nodeId": "node-studio", "name": "Mac Studio" }, "state": "online", "running": 2, "waiting": 3, "threads": 5 },
            { "machine": { "nodeId": "node-cloud", "name": "Cloud Linux" }, "state": "online", "path": "relay", "running": 4, "waiting": 1, "threads": 5 }
          ],
          "removed": ["node-mini"]
        }
        """
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: hubSock, rawJSON: deltaJSON)
        await client.waitForDrainIdle()

        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(Set(snap.machines.map(\.id)), Set(["env-hub", "node-studio", "node-cloud"]))
        let studio = try XCTUnwrap(snap.machines.first(where: { $0.id == "node-studio" }))
        XCTAssertEqual(studio.runningCount, 2)
        XCTAssertEqual(studio.waitingCount, 3)

        // Stale HostFrame::FleetDelta (seq 1 <= 2) must be ignored and never regress counts.
        let staleDeltaJSON = """
        {
          "type": "fleet_delta",
          "subId": "fs-1",
          "seq": 1,
          "updated": [
            { "machine": { "nodeId": "node-studio", "name": "Mac Studio" }, "state": "offline", "running": 0, "waiting": 0, "threads": 0 }
          ],
          "removed": ["node-cloud"]
        }
        """
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: hubSock, rawJSON: staleDeltaJSON)
        await client.waitForDrainIdle()

        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(Set(snap.machines.map(\.id)), Set(["env-hub", "node-studio", "node-cloud"]))
        XCTAssertEqual(snap.machines.first(where: { $0.id == "node-studio" })?.status, .online)
        XCTAssertEqual(snap.machines.first(where: { $0.id == "node-studio" })?.waitingCount, 3)
    }

    // MARK: - Bug 1b: Multi-machine pairing & Google Cloud multi-connect

    func testPairingSecondMachinePreservesFirstMachinePersistsAndDialsBothSockets() async throws {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let (m1, _) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-first", label: "MacBook Pro", nodeByte: 0x31, pubByte: 0x41
        )
        let (m2, _) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-second", label: "Mac Studio", nodeByte: 0x32, pubByte: 0x42
        )
        XCTAssertEqual(m1.id, "env-first")
        XCTAssertEqual(m2.id, "env-second")

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-first", "env-second"], "Pairing 2nd machine must preserve 1st machine as hub (index 0) and append 2nd")
        XCTAssertEqual(snap.machines.filter { $0.status == .online }.count, 2)
        XCTAssertEqual(store.loadPairedMachines().map(\.environmentID), ["env-first", "env-second"])
        XCTAssertEqual(bridge.closedSockets.count, 0, "Pairing 2nd machine must never close 1st machine's socket")

        // Relaunching a fresh LiveGoatCoreClient from the same store restores both machines and dials the active one,
        // which is the machine paired last. The other keeps its pairing and connects on request.
        let bridge2 = FakeNativeClientBridge()
        let store2 = NativePairedMachineStore(backend: keychain)
        let relaunched = LiveGoatCoreClient(bridge: bridge2, identity: .preview, machineStore: store2, enableNetworkMonitor: false)
        let relaunchedSnap = try await relaunched.loadWorkspaceSnapshot()
        XCTAssertEqual(relaunchedSnap.machines.map(\.id), ["env-first", "env-second"])
        XCTAssertEqual(bridge2.openedSockets.count, 1, "Relaunch must dial only the active machine")
        XCTAssertTrue(bridge2.openedSockets[0].socketID.contains("env-second"))
        _ = try await relaunched.reconnectMachine(id: "env-first")
        XCTAssertEqual(bridge2.openedSockets.count, 2)
        XCTAssertTrue(bridge2.openedSockets[1].socketID.contains("env-first"))
        XCTAssertTrue(bridge2.closedSockets.isEmpty, "Connecting the other machine must keep the active socket")
    }

    func testCloudAccountAdmitsMultipleMachinesAndUpdatesExistingRecordWithoutRefusal() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let keyRef = "goat.native.cloud.identity.test-session"
        let phoneKey = try bridge.newPhoneIdentity().noiseKeyB64

        try client.admitCloudAccountMachine(
            environmentID: "env-cloud-1",
            nodeID: "node-cloud-1",
            displayName: "Work MBP",
            remoteNoisePubB64: "pub-1",
            relays: ["wss://relay-a.example"],
            phoneKey: phoneKey,
            keyRef: keyRef
        )
        try client.admitCloudAccountMachine(
            environmentID: "env-cloud-2",
            nodeID: "node-cloud-2",
            displayName: "Home Studio",
            remoteNoisePubB64: "pub-2",
            relays: ["wss://relay-b.example"],
            phoneKey: phoneKey,
            keyRef: keyRef
        )

        var snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-cloud-1", "env-cloud-2"])
        XCTAssertEqual(store.loadPairedMachines().count, 2)
        XCTAssertEqual(bridge.openedSockets.map(\.nodeID), ["node-cloud-1"], "Only the home machine dials on load")
        _ = try await client.reconnectMachine(id: "env-cloud-2")
        XCTAssertEqual(bridge.openedSockets.map(\.nodeID), ["node-cloud-1", "node-cloud-2"])

        // Re-admitting an already-paired machine with updated relays/name must update cleanly instead of throwing refused.
        try client.admitCloudAccountMachine(
            environmentID: "env-cloud-1",
            nodeID: "node-cloud-1",
            displayName: "Work MBP Renamed",
            remoteNoisePubB64: "pub-1",
            relays: ["wss://relay-c.example"],
            phoneKey: phoneKey,
            keyRef: keyRef
        )
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-cloud-1", "env-cloud-2"])
        XCTAssertEqual(snap.machines.first(where: { $0.id == "env-cloud-1" })?.name, "Work MBP Renamed")
    }

    @MainActor
    func testHubStoreReportsDependentFleetPeersForChangeHubSafety() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let (_, hubSock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-hub", label: "Hub Mac", nodeByte: 0x51, pubByte: 0x61
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: hubSock,
            rawJSON: """
            {"type":"fleet","subId":"f","snapshot":{"machines":[
              {"penNodeId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","status":{"machine":{"nodeId":"node-peer","name":"Mac Studio"},"state":"online","enabled":true,"link":{"state":"connected"}}}
            ]}}
            """
        )
        await client.waitForDrainIdle()

        let hubStore = GoatCorePairingHubStore(client: client)
        XCTAssertEqual(hubStore.dependentLabels(hubEnvironmentId: "env-hub"), ["Mac Studio"])
    }

    // MARK: - Bug 3: Live Bots via subscribe_cards + Remote Hub Pool Roster

    func testLiveBotsPopulatedFromSubscribeCardsEvenWhenListBotsIsRefused() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)

        // Real paired phone policy (`phone_policy.rs:177`): local list_bots is ALWAYS LocalUiOnly!
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (false, nil, "local_ui_only")
            }
            return (true, #"{"ok":true}"#, nil)
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-mbp", label: "JUN MBP", nodeByte: 0x71, pubByte: 0x81
        )

        // Emit cards_reset, thread cards for bot sessions, bot_changed (member FIRST, main SECOND, archived THIRD), cards_caught_up.
        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: sock, rawJSON: #"{"type":"cards_reset","subId":"c"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: sock,
            rawJSON: """
            {"type":"cards_changed","subId":"c","cards":[
              {"id":"thr-goat-main","title":"GOAT Bot","kind":"bot","status":"input","openAsks":1,"unread":true,"latestAnswerExcerpt":"Waiting for your approval on PR #12"},
              {"id":"thr-researcher","title":"Researcher","kind":"bot","status":"working","unread":false,"activeRunStartedAt":"2026-12-20T06:00:00Z"}
            ]}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: sock,
            rawJSON: """
            {"type":"bot_changed","subId":"c","bot":{
              "botId":"researcher",
              "role":"member",
              "name":"Researcher",
              "purpose":"Deep codebase analysis",
              "sessionThreadId":"thr-researcher",
              "face":{"shape":"classic","color":"slate","goat":false}
            }}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: sock,
            rawJSON: """
            {"type":"bot_changed","subId":"c","bot":{
              "botId":"goat",
              "role":"main",
              "name":"GOAT Bot",
              "purpose":"Primary personal coordinator",
              "sessionThreadId":"thr-goat-main",
              "face":{"shape":"classic","color":"slate","goat":true}
            }}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: sock,
            rawJSON: """
            {"type":"bot_changed","subId":"c","bot":{
              "botId":"archived-bot",
              "role":"member",
              "name":"Old Bot",
              "purpose":"Retired",
              "sessionThreadId":"thr-old",
              "archivedAt":"2026-12-01T00:00:00Z"
            }}
            """
        )
        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        var snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.count, 2, "Expected main GOAT Bot + active member bot (archived excluded)")
        XCTAssertEqual(snap.bots[0].id, "goat", "Main bot (role=main) must be sorted first so BotsTab classifies it as .main")
        XCTAssertEqual(snap.bots[0].name, "GOAT Bot")
        XCTAssertEqual(snap.bots[0].machineID, "env-mbp")
        XCTAssertEqual(snap.bots[0].activeThreadID, "env-mbp::thr-goat-main")
        XCTAssertEqual(snap.bots[0].activityState, .needsAttention)
        XCTAssertTrue(snap.bots[0].needsYou)
        XCTAssertEqual(snap.bots[0].unreadCount, 1)
        XCTAssertEqual(snap.bots[0].latestAnswerExcerpt, "Waiting for your approval on PR #12")

        XCTAssertEqual(snap.bots[1].id, "researcher")
        XCTAssertEqual(snap.bots[1].activeThreadID, "env-mbp::thr-researcher")
        XCTAssertEqual(snap.bots[1].activityState, .working)
        XCTAssertNotNil(snap.bots[1].workingStartedAt)

        // BotsState classification must recognize snap.bots[0] as .main and snap.bots[1] as .member.
        let entries = BotRosterEntry.entries(from: snap.bots)
        XCTAssertEqual(entries.first?.id, "goat")
        XCTAssertEqual(entries.first?.kind, .main)

        // Emit bot_removed -> researcher disappears immediately.
        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: sock, rawJSON: #"{"type":"bot_removed","subId":"c","botId":"researcher"}"#)
        await client.waitForDrainIdle()
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.map(\.id), ["goat"])

        // Emit bot_upsert / bot_delete / bot_profiles aliases.
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: sock,
            rawJSON: #"{"type":"bot_upsert","subId":"c","bot":{"botId":"designer","role":"member","name":"Designer","purpose":"UI polish","sessionThreadId":"thr-des"}}"#
        )
        await client.waitForDrainIdle()
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.map(\.id), ["goat", "designer"])

        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: sock, rawJSON: #"{"type":"bot_delete","subId":"c","botId":"designer"}"#)
        await client.waitForDrainIdle()
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.map(\.id), ["goat"])
    }

    func testSecondaryHostPoolOwnerRelaysRemoteHubBotsViaMachineScopedListBots() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)

        bridge.rpcResponder = { method, paramsJSON in
            if method == "list_bots" {
                let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
                if let machine = obj?["machine"] as? [String: Any], (machine["nodeId"] as? String) == "node-pool-hub" {
                    return (
                        true,
                        #"{"bots":[{"botId":"goat","role":"main","name":"Hub GOAT Bot","purpose":"Pool Hub Bot","sessionThreadId":"thr-hub-main"}]}"#,
                        nil
                    )
                }
                return (false, nil, "local_ui_only")
            }
            return (true, #"{"ok":true}"#, nil)
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-secondary", label: "Secondary Mac", nodeByte: 0x91, pubByte: 0xA1
        )
        // Secondary host delivers empty local bots on cards_caught_up + host_status naming remote poolOwner.
        bridge.emitInboundFrame(environmentID: "env-secondary", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-secondary",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","nodeId":"node-pool-hub","clusterId":"c1","generation":1,"rosterRevision":1,"roster":{"main":"goat"}},
             "poolMain":{"nodeId":"node-pool-hub","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.count, 1)
        XCTAssertEqual(snap.bots[0].id, "goat")
        XCTAssertEqual(snap.bots[0].name, "Hub GOAT Bot")
        XCTAssertEqual(snap.bots[0].machineID, "node-pool-hub")
        XCTAssertEqual(snap.bots[0].activeThreadID, "node-pool-hub::thr-hub-main")
    }

    // MARK: - Addendum: >32 Bot Chat Tabs (64+ uncapped tabs + bot_chat_tab open/close/reopen)

    func testBotChatTabsDecodeUncapped64PlusAndWireOpenCloseReopenRPCs() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, paramsJSON in
            if method == "bot_chat_tab" {
                let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
                let action = obj?["action"] as? [String: Any]
                let op = action?["op"] as? String ?? ""
                if op == "open" {
                    return (
                        true,
                        #"{"botId":"goat","threadId":"thr-tab-65","bot":{"botId":"goat","role":"main","name":"GOAT Bot","sessionThreadId":"thr-main","chatTabs":[{"threadId":"thr-tab-65"}]}}"#,
                        nil
                    )
                }
                if op == "close" {
                    let closedID = action?["threadId"] as? String ?? ""
                    return (
                        true,
                        #"{"botId":"goat","threadId":"\#(closedID)","bot":{"botId":"goat","role":"main","name":"GOAT Bot","sessionThreadId":"thr-main","chatTabs":[{"threadId":"\#(closedID)","closedAt":"2026-12-20T07:00:00Z"}]}}"#,
                        nil
                    )
                }
                if op == "reopen" {
                    let reopenID = (action?["threadId"] as? String) ?? "thr-tab-65"
                    return (
                        true,
                        #"{"botId":"goat","threadId":"\#(reopenID)","bot":{"botId":"goat","role":"main","name":"GOAT Bot","sessionThreadId":"thr-main","chatTabs":[{"threadId":"\#(reopenID)"}]}}"#,
                        nil
                    )
                }
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-tabs", label: "Tabs Mac", nodeByte: 0xB1, pubByte: 0xC1
        )
        bridge.emitInboundFrame(
            environmentID: "env-tabs",
            socketID: sock,
            rawJSON: #"{"type":"host_status","subId":"hs","botChatTabs":true}"#
        )

        // Build 64 open chatTabs + 2 closed chatTabs (>32 cap test!).
        var tabObjects: [[String: Any]] = (1...64).map { idx in
            ["threadId": "thr-tab-\(idx)"]
        }
        tabObjects.append(["threadId": "thr-closed-1", "closedAt": "2026-12-20T01:00:00Z"])
        tabObjects.append(["threadId": "thr-closed-2", "closedAt": "2026-12-20T02:00:00Z"])

        let botPayload: [String: Any] = [
            "type": "bot_changed",
            "subId": "c",
            "bot": [
                "botId": "goat",
                "role": "main",
                "name": "GOAT Bot",
                "purpose": "Primary",
                "sessionThreadId": "thr-main",
                "chatTabs": tabObjects,
            ],
        ]
        bridge.emitInboundFrame(
            environmentID: "env-tabs",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(botPayload)
        )
        // Also emit a live card for tab #64 to verify live card title & working state rollup.
        bridge.emitInboundFrame(
            environmentID: "env-tabs",
            socketID: sock,
            rawJSON: #"{"type":"card_changed","subId":"c","card":{"id":"thr-tab-64","title":"Tab 64 Analysis","kind":"bot","status":"working","unread":true}}"#
        )
        bridge.emitInboundFrame(environmentID: "env-tabs", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        // Verify all 65 open chats (1 session + 64 tabs, 0 closed) are surfaced without any 32 cap!
        let fullBots = try await client.goatBotList()
        XCTAssertEqual(fullBots.count, 1)
        let goatBot = try XCTUnwrap(fullBots.first)
        XCTAssertTrue(goatBot.chatTabsSupported)
        XCTAssertEqual(goatBot.chats.count, 65, "Must surface session thread + all 64 open chat tabs without any 32-tab cap")
        XCTAssertEqual(goatBot.chats.first?.id, "thr-main")
        XCTAssertEqual(goatBot.chats.last?.id, "thr-tab-64")
        XCTAssertEqual(goatBot.chats.last?.title, "Tab 64 Analysis")
        XCTAssertFalse(goatBot.chats.contains(where: { $0.id == "thr-closed-1" || $0.id == "thr-closed-2" }))

        // confirmedBot must accept the 64th open chat tab and reject closed tabs.
        let confirmed64 = try client.confirmedBot("env-tabs::goat", thread: "thr-tab-64")
        XCTAssertEqual(confirmed64.threadId, "thr-tab-64")
        XCTAssertThrowsError(try client.confirmedBot("env-tabs::goat", thread: "thr-closed-1"))

        // WorkspaceSnapshot.bots must also roll up working/unread state from tab #64.
        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.first?.activityState, .working)
        XCTAssertEqual(snap.bots.first?.unreadCount, 1)

        // Verify bot_chat_tab open / close / reopen RPCs.
        let opened = try await client.goatBotOpenChat(botID: "env-tabs::goat")
        XCTAssertEqual(opened.id, "thr-tab-65")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "bot_chat_tab" && $0.paramsJSON.contains("\"open\"") }))

        try await client.goatBotCloseChat(botID: "env-tabs::goat", chatID: "thr-tab-65")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "bot_chat_tab" && $0.paramsJSON.contains("\"close\"") && $0.paramsJSON.contains("thr-tab-65") }))

        let reopened = try await client.goatBotReopenChat(botID: "env-tabs::goat", chatID: "thr-tab-65")
        XCTAssertEqual(reopened.id, "thr-tab-65")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "bot_chat_tab" && $0.paramsJSON.contains("\"reopen\"") && $0.paramsJSON.contains("thr-tab-65") }))
    }

    @MainActor
    func testBotChatSwitcherHandles64PlusTabsAndFleetPairUsesAddServerIntent() async throws {
        // 1. Live stack -> ClientGoatBotFullService -> GoatBotFullViewModel handles 65 chats cleanly (zero cap, selectable 65th tab).
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let live = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[]}"#, nil) }
            return (false, nil, "local_ui_only")
        }
        let (_, sock) = try await Self.pairAndConnect(
            client: live, bridge: bridge, environmentID: "env-switcher", label: "Switcher Mac", nodeByte: 0xD1, pubByte: 0xE1
        )
        bridge.emitInboundFrame(environmentID: "env-switcher", socketID: sock, rawJSON: #"{"type":"host_status","subId":"hs","botChatTabs":true}"#)
        let tabObjects: [[String: Any]] = (1...64).map { ["threadId": "thr-tab-\($0)"] }
        let botPayload: [String: Any] = [
            "type": "bot_changed",
            "subId": "c",
            "bot": [
                "botId": "goat",
                "role": "main",
                "name": "GOAT Bot",
                "purpose": "Primary",
                "sessionThreadId": "thr-main",
                "chatTabs": tabObjects,
            ],
        ]
        bridge.emitInboundFrame(environmentID: "env-switcher", socketID: sock, rawJSON: LiveGoatCoreClientProjections.encodeJSON(botPayload))
        bridge.emitInboundFrame(environmentID: "env-switcher", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await live.waitForDrainIdle()

        let vm = GoatBotFullViewModel(service: ClientGoatBotFullService(client: live))
        await vm.start()
        XCTAssertEqual(vm.chats.count, 65)
        XCTAssertTrue(vm.showsChatSwitcher)
        vm.selectChat("thr-tab-64")
        XCTAssertEqual(vm.chatID, "thr-tab-64")

        // 2. openFleetPair and AccountMenu .pairMachine pass intent=add-server when machines exist.
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        workspace.navigator.selectSettingsTab()
        GoatAppDestinations.openFleetPair(in: workspace.navigator)
        let lastRoute = try XCTUnwrap(workspace.navigator.path.last)
        XCTAssertEqual(lastRoute.name, .settingsEnvironmentNew)
        XCTAssertEqual(lastRoute.pairingParams?.values["intent"], "add-server")

        workspace.selectedTab = .threads
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.pairMachine)
        let menuRoute = try XCTUnwrap(workspace.navigator.path.last)
        XCTAssertEqual(menuRoute.name, .settingsEnvironmentNew)
        XCTAssertEqual(menuRoute.pairingParams?.values["intent"], "add-server")
    }

    // MARK: - C-Gate R1 P1/P2 Regression Coverage

    func testCGateP1Fixes_CloudLineageFleetPeerSelectionPoolInvalidationAndDualFeedOrder() async throws {
        // P1-1: Cloud admit refuses mismatched lineage/key and deletePhoneNoiseKey clears memoryCache.
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let (_, hubSock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-qr", label: "QR Hub", nodeByte: 0x21, pubByte: 0x31
        )
        let cloudKey = try bridge.newPhoneIdentity().noiseKeyB64
        let cloudRef = "goat.native.cloud.identity.p1-test"
        XCTAssertThrowsError(try client.admitCloudAccountMachine(
            environmentID: "env-qr",
            nodeID: "node-qr",
            displayName: "Hijack",
            remoteNoisePubB64: "other-pub",
            relays: ["wss://r.example"],
            phoneKey: cloudKey,
            keyRef: cloudRef
        ), "Must refuse overwriting a direct QR-paired host with a cloud keyRef")

        XCTAssertTrue(store.savePhoneNoiseKeyB64(cloudKey, forKeyRef: cloudRef))
        XCTAssertEqual(store.loadPhoneNoiseKeyB64(forKeyRef: cloudRef), cloudKey)
        XCTAssertTrue(store.deletePhoneNoiseKey(forKeyRef: cloudRef))
        XCTAssertNil(store.loadPhoneNoiseKeyB64(forKeyRef: cloudRef), "deletePhoneNoiseKey must clear both Keychain and memoryCache")

        // P1-2: Selecting a fleet peer keeps Keychain activeMachineID on paired host and unscoped resolveEnvironmentID safe.
        bridge.emitInboundFrame(
            environmentID: "env-qr",
            socketID: hubSock,
            rawJSON: """
            {"type":"fleet_summary","subId":"fs","seq":1,"machines":[
              {"machine":{"nodeId":"node-peer-1","name":"Studio Peer"},"state":"online","running":1,"waiting":0}
            ]}
            """
        )
        await client.waitForDrainIdle()
        _ = try await client.selectMachine(id: "node-peer-1")
        XCTAssertEqual(store.loadActiveMachineID(), "env-qr", "Keychain activeMachineID must stay on a directly paired host")
        XCTAssertEqual(try client.resolveEnvironmentID(explicit: nil), "env-qr", "Unscoped RPC must not resolve to non-socket fleet peer")

        // P1-4: Once fleet_summary answered, independent `fleet` frame must not clobber it; delta applies updated before removed.
        bridge.emitInboundFrame(
            environmentID: "env-qr",
            socketID: hubSock,
            rawJSON: #"{"type":"fleet","subId":"f","snapshot":{"machines":[]}}"#
        )
        await client.waitForDrainIdle()
        var snap = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(snap.machines.contains(where: { $0.id == "node-peer-1" }), "fleet frame must not clobber authoritative fleet_summary")

        bridge.emitInboundFrame(
            environmentID: "env-qr",
            socketID: hubSock,
            rawJSON: """
            {"type":"fleet_delta","subId":"fs","seq":2,
             "updated":[{"machine":{"nodeId":"node-peer-1","name":"Studio Peer"},"state":"online"}],
             "removed":["node-peer-1"]}
            """
        )
        await client.waitForDrainIdle()
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(snap.machines.contains(where: { $0.id == "node-peer-1" }), "fleet_delta must apply updated before removed")
    }

    func testCGateP1P2Fixes_PoolRevisionRefreshClearanceCrossHostMainSortAndCloseSessionGuard() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)

        final class RevisionBox: @unchecked Sendable {
            private let lock = NSLock()
            var label = "Hub Bot v1"
            func set(_ next: String) { lock.withLock { label = next } }
            func get() -> String { lock.withLock { label } }
        }
        let revBox = RevisionBox()
        bridge.rpcResponder = { method, paramsJSON in
            if method == "list_bots",
               let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
               let machine = obj["machine"] as? [String: Any],
               (machine["nodeId"] as? String) == "node-hub-remote" {
                return (
                    true,
                    #"{"bots":[{"botId":"goat","role":"main","name":"\#(revBox.get())","sessionThreadId":"thr-hub-main"}]}"#,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-sec", label: "Secondary", nodeByte: 0x45, pubByte: 0x55
        )
        // Secondary has a local member bot only; remote Pool Hub owns the main bot.
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: sock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"local-helper","role":"member","name":"Helper","sessionThreadId":"thr-helper"}}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs","remoteBotRevision":1,
             "poolOwner":{"v":1,"phase":"ready","nodeId":"node-hub-remote","clusterId":"c1","generation":1,"rosterRevision":1,"roster":{"main":"goat"}},
             "poolMain":{"nodeId":"node-hub-remote","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()

        var snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.first?.id, "goat", "Main bot from remote Pool Hub must be promoted to index 0 across multi-host roster")
        XCTAssertEqual(snap.bots.first?.name, "Hub Bot v1")

        // Bumping remoteBotRevision must re-fetch remote Pool Hub bots.
        revBox.set("Hub Bot v2")
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs","remoteBotRevision":2,
             "poolOwner":{"v":1,"phase":"ready","nodeId":"node-hub-remote","clusterId":"c1","generation":1,"rosterRevision":1,"roster":{"main":"goat"}},
             "poolMain":{"nodeId":"node-hub-remote","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.first?.name, "Hub Bot v2")

        // Clearing poolOwner must immediately drop phantom remote Pool Hub bots.
        bridge.emitInboundFrame(environmentID: "env-sec", socketID: sock, rawJSON: #"{"type":"host_status","subId":"hs"}"#)
        await client.waitForDrainIdle()
        snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.map(\.id), ["local-helper"], "Cleared poolOwner must purge remote Pool Hub bots")

        // P2-3: Closing the bot's main sessionThreadId must be refused locally without sending bot_chat_tab.
        do {
            try await client.goatBotCloseChat(botID: "env-sec::local-helper", chatID: "thr-helper")
            XCTFail("Expected refusal when closing sessionThreadId")
        } catch {
            XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "bot_chat_tab" }))
        }
    }
}
