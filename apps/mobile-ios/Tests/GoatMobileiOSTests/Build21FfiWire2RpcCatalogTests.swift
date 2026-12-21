import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for Build 21 Lane `iOS-21-FFI-Wire-2` (R-19A + R-19B + R-20AB/EF):
/// 1. R-19A: `wireBuildRoutedRpcEnvelope[WithGates]`, `wireCheckRemoteCommandGate`,
///    `wireParseRemoteGateFlagsJson`, auto-`machine` injection, and fail-closed remote rejection.
/// 2. R-19B: `remoteCatalogParseCardMetadataJson`, `remoteCatalogHydrateReadPage`,
///    `remoteCatalogMergeHydratedMetadata`, `remoteCatalogPlanPeerSubscriptions` (`pairedPhoneOneHop`
///    vs `hubRelayed`), and `LiveHostCatalogStore` integration.
/// 3. R-20A: `modelSwitchPlan` / `sanitizeModelOptions` preserving real `providerInstanceId`
///    and sanitizing `optionDescriptors`.
/// 4. R-20EF: `usageCollapseLimitPeers` & `deferredParseFoldedTurnRangesJson` FFI seams.
/// 5. Source audit proving `#if canImport(GoatClientCore)` wires all canonical Rust FFI exports.
final class Build21FfiWire2RpcCatalogTests: XCTestCase {
    private static let hubEnvID = "550e8400-e29b-41d4-a716-446655440000"
    private static let peerEnvID = "660e8400-e29b-41d4-a716-446655440001"
    private static let penNodeID = "gr2q7gf5lh6pzfdnurnkvputhm"

    // MARK: - 1. R-19A Routed RPC Envelope & Remote Command Gates

    func testR19A_RoutedRpcEnvelopeAutoInjectsMachineAndFailsClosed() throws {
        // Remote peer auto-injects `machine: { nodeId, name }` and synthesizes canonical wire headers.
        let remote = try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "git_status",
            paramsJSON: #"{"cwd":"/srv/goat"}"#,
            targetNodeID: Self.peerEnvID,
            targetMachineName: "Mac mini",
            transportEnvID: Self.hubEnvID,
            reqID: "req-1",
            clientRequestID: "cli-1",
            gateFlags: MobileWireRoutingBridge.allSupportedRemoteCommandGateFlags()
        )
        XCTAssertTrue(remote.isRemote)
        XCTAssertEqual(remote.injectedMachine?.nodeID, Self.peerEnvID)
        XCTAssertEqual(remote.injectedMachine?.name, "Mac mini")
        let payload = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(remote.payloadJSON))
        XCTAssertEqual(payload["type"] as? String, "git_status")
        XCTAssertEqual(payload["reqId"] as? String, "req-1")
        XCTAssertEqual(payload["clientRequestId"] as? String, "cli-1")
        let machine = try XCTUnwrap(payload["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, Self.peerEnvID)
        XCTAssertEqual(machine["name"] as? String, "Mac mini")
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(remote.paramsJSON))
        XCTAssertNil(params["type"])
        XCTAssertNil(params["reqId"])
        XCTAssertEqual((params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)

        // Local call strips redundant self-`machine` on OptionalMachineRef frames.
        let local = try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "git_status",
            paramsJSON: #"{"cwd":"/srv/goat","machine":{"nodeId":"\#(Self.hubEnvID)","name":"Hub"}}"#,
            targetNodeID: Self.hubEnvID,
            targetMachineName: "Hub",
            transportEnvID: Self.hubEnvID,
            reqID: "req-2",
            clientRequestID: "cli-2"
        )
        XCTAssertFalse(local.isRemote)
        XCTAssertNil(local.injectedMachine)
        let localParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(local.paramsJSON))
        XCTAssertNil(localParams["machine"])

        // Fail-closed: conflated 26-char Pen node ID rejected.
        XCTAssertThrowsError(try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "git_status",
            paramsJSON: #"{"cwd":"/srv/goat"}"#,
            targetNodeID: Self.penNodeID,
            transportEnvID: Self.hubEnvID,
            reqID: "req-3",
            clientRequestID: "cli-3"
        )) { error in
            XCTAssertEqual(error as? MobileWireRoutedRpcError, .conflatedPenNodeID(field: "target_node_id"))
        }

        // Fail-closed: unparsed `goat2-remote:` threadId rejected.
        XCTAssertThrowsError(try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "read_page",
            paramsJSON: #"{"threadId":"goat2-remote:lidge:thr-1"}"#,
            targetNodeID: Self.peerEnvID,
            transportEnvID: Self.hubEnvID,
            reqID: "req-4",
            clientRequestID: nil
        )) { error in
            XCTAssertEqual(error as? MobileWireRoutedRpcError, .unparsedRemoteThreadID)
        }

        // Fail-closed: local-only & refused methods rejected for remote peer.
        XCTAssertThrowsError(try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "list_bot_notes",
            paramsJSON: #"{"botId":"bot-1"}"#,
            targetNodeID: Self.peerEnvID,
            transportEnvID: Self.hubEnvID,
            reqID: "req-5",
            clientRequestID: "cli-5"
        )) { error in
            XCTAssertEqual(error as? MobileWireRoutedRpcError, .localOnlyRemoteAttempt(method: "list_bot_notes"))
        }
        XCTAssertThrowsError(try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "rewind_branch",
            paramsJSON: #"{"threadId":"thr-1"}"#,
            targetNodeID: Self.peerEnvID,
            transportEnvID: Self.hubEnvID,
            reqID: "req-6",
            clientRequestID: "cli-6"
        )) { error in
            XCTAssertEqual(error as? MobileWireRoutedRpcError, .remoteUnsupported(method: "rewind_branch"))
        }

        // Fail-closed: outdated host gate (`remotePanels: false`) blocks remote panel RPC before sending.
        let gateFlags = try MobileWireRoutingBridge.parseRemoteGateFlags(
            fromHostStatusJSON: #"{"type":"host_status","remotePanels":false,"remoteSettings":true,"remoteMemory":false}"#
        )
        XCTAssertFalse(gateFlags.remotePanels)
        XCTAssertTrue(gateFlags.remoteSettings)
        XCTAssertFalse(gateFlags.remoteMemory)
        let panelBlock = try MobileWireRoutingBridge.checkRemoteCommandGate(
            method: "git_status",
            paramsJSON: #"{"cwd":"/srv/goat"}"#,
            machine: RemoteMachineWireTarget(nodeID: Self.peerEnvID, name: "Mac mini"),
            gateFlags: gateFlags
        )
        XCTAssertEqual(panelBlock?.category, "panels")
        XCTAssertEqual(panelBlock?.reason, "remote_outdated")
        XCTAssertTrue(panelBlock?.detailMessage.contains("Mac mini") == true)

        XCTAssertThrowsError(try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "git_status",
            paramsJSON: #"{"cwd":"/srv/goat"}"#,
            targetNodeID: Self.peerEnvID,
            targetMachineName: "Mac mini",
            transportEnvID: Self.hubEnvID,
            reqID: "req-7",
            clientRequestID: "cli-7",
            gateFlags: gateFlags
        )) { error in
            guard case .remoteCapabilityBlocked(let method, let category, _, let reason, _) = error as? MobileWireRoutedRpcError else {
                return XCTFail("Expected remoteCapabilityBlocked, got \(error)")
            }
            XCTAssertEqual(method, "git_status")
            XCTAssertEqual(category, "panels")
            XCTAssertEqual(reason, "remote_outdated")
        }

        // Non-host_status frame rejected by parseRemoteGateFlags; numeric 1/0 must not parse as Bool.
        XCTAssertThrowsError(try MobileWireRoutingBridge.parseRemoteGateFlags(
            fromHostStatusJSON: #"{"type":"error","message":"oops"}"#
        ))
        let numericNotBool = try MobileWireRoutingBridge.parseRemoteGateFlags(
            fromHostStatusJSON: #"{"type":"host_status","remotePanels":1,"remoteSettings":1}"#
        )
        XCTAssertFalse(numericNotBool.remotePanels)
        XCTAssertFalse(numericNotBool.remoteSettings)

        // P1-1: LocalUiOnly method with bad cwd must STILL fail closed (never bypassed by common-field error).
        XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("browse_directory", paramsJSON: #"{"cwd":"relative/path"}"#))
        XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("create_directory", paramsJSON: #"{"cwd":"~/bad"}"#))
        XCTAssertTrue(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("list_bots", paramsJSON: "{}"))
        XCTAssertTrue(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("query_usage", paramsJSON: "{}"))
        XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("update_bot", paramsJSON: #"{"botId":"b1","name":"Renamed"}"#))
        XCTAssertTrue(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(
            "update_bot",
            paramsJSON: #"{"botId":"b1","expectedPoolOwner":{"clusterId":"c1","nodeId":"n1","generation":"1","rosterRevision":"1"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}"#
        ))

        // P2-2: R-19A `"machine": null` rejected; `read_page` uses `request_no_client_request_id` header.
        XCTAssertThrowsError(try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "git_status", paramsJSON: #"{"cwd":"/srv","machine":null}"#,
            targetNodeID: Self.peerEnvID, transportEnvID: Self.hubEnvID, reqID: "req-null", clientRequestID: "cli-null"
        ))
        let readPageEnv = try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: "read_page", paramsJSON: #"{"threadId":"thr-1"}"#,
            targetNodeID: Self.peerEnvID, transportEnvID: Self.hubEnvID, reqID: "req-rp", clientRequestID: nil
        )
        XCTAssertEqual(readPageEnv.wireHeaderKind, "request_no_client_request_id")
    }

    func testCGateR1_RealOlderHostStatusOmittingRemoteFlagsAndDirectSocketValidationFailClosed() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID, nodeID: Self.penNodeID, displayName: "Home Hub",
                remoteNoisePubB64: Data(repeating: 0x31, count: 32).base64EncodedString(),
                relays: [], direct: ["127.0.0.1:4190"], hostAddress: "127.0.0.1:4190", routeKindRaw: "direct_lan"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID, socketID: socketID,
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(Self.hubEnvID)","label":"Home Hub","scopes":["orchestration:read","orchestration:operate"]}"#
        )
        // P1-2: Real older host sends full `host_status` (`pressure`/`disk`/`admission`) omitting `remote*` keys!
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID, socketID: socketID,
            rawJSON: #"{"type":"host_status","subId":"hs-1","pressure":{},"disk":{},"admission":{}}"#
        )
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID, socketID: socketID,
            rawJSON: #"{"type":"fleet_summary","seq":1,"homeNodeId":"\#(Self.hubEnvID)","machines":[{"machine":{"nodeId":"\#(Self.peerEnvID)","name":"Mac mini"},"state":"online","enabled":true,"hidden":false}]}"#
        )

        // Omitted `remotePanels` MUST fail closed with `remote_outdated` (never fail open).
        bridge.recordedRPCs.removeAll()
        do {
            _ = try await client.performCanonicalRPCWithStructuredError(
                environmentID: Self.peerEnvID, method: "git_status", paramsJSON: #"{"cwd":"/srv/goat"}"#, clientRequestID: "cli-old-1"
            )
            XCTFail("Expected remote_outdated on older host omitting remotePanels")
        } catch let structured as LiveStructuredRPCError {
            XCTAssertEqual(structured.reason, "remote_outdated")
        }

        // P1-3: Direct socket strips redundant self-`machine` on OptionalMachineRef.
        bridge.rpcResponder = { _, _ in (true, #"{"ok":true}"#, nil) }
        _ = try await client.performCanonicalRPC(
            environmentID: Self.hubEnvID, method: "git_status",
            paramsJSON: #"{"cwd":"/srv/goat","machine":{"nodeId":"\#(Self.hubEnvID)","name":"Home Hub"}}"#,
            clientRequestID: "cli-self-1"
        )
        let selfCall = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "git_status" }))
        let selfParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(selfCall.paramsJSON))
        XCTAssertNil(selfParams["machine"], "Direct socket must strip redundant self-machine")

        // P1-3: Direct socket rejects pre-routed LocalOnly (`list_bot_notes`) and conflated Pen node ID.
        bridge.recordedRPCs.removeAll()
        do {
            _ = try await client.performCanonicalRPC(
                environmentID: Self.hubEnvID, method: "list_bot_notes",
                paramsJSON: #"{"botId":"b1","machine":{"nodeId":"\#(Self.peerEnvID)","name":"Mac mini"}}"#,
                clientRequestID: "cli-localonly-1"
            )
            XCTFail("Expected pre-routed list_bot_notes with remote machine to fail closed")
        } catch {}
        do {
            _ = try await client.performCanonicalRPC(
                environmentID: Self.hubEnvID, method: "git_status",
                paramsJSON: #"{"cwd":"/srv","machine":{"nodeId":"\#(Self.penNodeID)","name":"Pen"}}"#,
                clientRequestID: "cli-pen-1"
            )
            XCTFail("Expected pre-routed conflated Pen node ID to fail closed")
        } catch {}
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
    }

    func testCGateR1_P2_ModelSwitchDeferredRangesAndPeerSubsParity() throws {
        // R-20A commandType, `"default"` rejection, and cross-provider option strip when descriptors omitted.
        let samePlan = try MobileWireRoutingBridge.planModelSwitch(
            targetModelID: "gemini-4-neon", targetProviderInstanceID: "antigravity", priorProviderInstanceID: "antigravity"
        )
        XCTAssertEqual(samePlan.commandType, "thread.model-selection.set")
        let crossPlan = try MobileWireRoutingBridge.planModelSwitch(
            targetModelID: "gpt-5", targetProviderInstanceID: "codex", priorProviderInstanceID: "antigravity",
            requestedOptionsJSON: #"[{"id":"reasoningEffort","value":"high"}]"#, optionDescriptorsJSON: nil
        )
        XCTAssertEqual(crossPlan.commandType, "provider.switch")
        XCTAssertEqual(crossPlan.strippedOptionIDs, ["reasoningEffort"])
        XCTAssertThrowsError(try MobileWireRoutingBridge.planModelSwitch(
            targetModelID: "gpt-5", targetProviderInstanceID: "default", priorProviderInstanceID: nil
        ))

        // R-20F empty JSON -> [], nested page.foldedTurns, filtering invalid seqs, and safe UInt32 overflow.
        XCTAssertTrue(try MobileWireRoutingBridge.parseFoldedTurnRangesJSON("   ").isEmpty)
        let nested = try MobileWireRoutingBridge.parseFoldedTurnRangesJSON(
            #"{"page":{"foldedTurns":[{"runId":"","fromSeq":1,"toSeq":2},{"runId":"r0","fromSeq":0,"toSeq":2},{"runId":"rBad","fromSeq":5,"toSeq":3},{"runId":"rOk","fromSeq":2,"toSeq":9,"omittedItems":999999999999}]}}"#
        )
        XCTAssertEqual(nested.count, 1)
        XCTAssertEqual(nested[0].runID, "rOk")
        XCTAssertEqual(nested[0].omittedItems, 0)

        // R-19B `rsub:<tag>:<nodeId>`, empty requestedTopics -> all 5, and nil-seq preservation in merge.
        let directAll = try MobileWireRoutingBridge.planDirectPeerSubscriptions(
            peerNodeID: Self.peerEnvID, displayName: "Mac mini", requestedTopics: []
        )
        XCTAssertEqual(directAll.count, 5)
        XCTAssertEqual(directAll.first?.subID, "rsub:prov:\(Self.peerEnvID)")
        let emptyMerged = MobileWireRoutingBridge.mergeHydratedMetadata(
            current: MobileWireHydratedThreadMetadata(
                machineNodeID: nil, machineDisplayName: nil, rawThreadID: "t1", title: nil, projectID: nil, parentThreadID: nil,
                workspaceCwd: nil, workspaceRoot: nil, worktreePath: nil, branch: nil, providerInstanceID: nil, modelID: "m1",
                modelOptions: [], interactionMode: "plan", runtimeMode: nil, titleSeq: nil, engineSeq: 2, modeSeq: 2,
                workspaceSeq: nil, highestLineSeq: 2, hydratedFromReadPage: true, hasAuthoritativeCard: false
            ),
            incoming: MobileWireHydratedThreadMetadata(
                machineNodeID: nil, machineDisplayName: nil, rawThreadID: "t1", title: nil, projectID: nil, parentThreadID: nil,
                workspaceCwd: nil, workspaceRoot: nil, worktreePath: nil, branch: nil, providerInstanceID: "antigravity", modelID: nil,
                modelOptions: [], interactionMode: "build", runtimeMode: "full-access", titleSeq: nil, engineSeq: 1, modeSeq: 5,
                workspaceSeq: nil, highestLineSeq: 5, hydratedFromReadPage: true, hasAuthoritativeCard: false
            )
        )
        XCTAssertNil(emptyMerged.titleSeq)
        XCTAssertEqual(emptyMerged.providerInstanceID, "antigravity")
        XCTAssertEqual(emptyMerged.interactionMode, "build")
    }

    func testR19A_LiveClientBlocksRemotePanelRPCWhenHostStatusExplicitlySetsRemotePanelsFalse() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.penNodeID,
                displayName: "Home Hub",
                remoteNoisePubB64: Data(repeating: 0x21, count: 32).base64EncodedString(),
                relays: [],
                direct: ["127.0.0.1:4190"],
                hostAddress: "127.0.0.1:4190",
                routeKindRaw: "direct_lan"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(Self.hubEnvID)","label":"Home Hub","scopes":["orchestration:read","orchestration:operate"]}"#
        )
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: #"{"type":"host_status","remotePanels":false,"remoteSettings":true}"#
        )
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: #"{"type":"fleet_summary","seq":1,"homeNodeId":"\#(Self.hubEnvID)","machines":[{"machine":{"nodeId":"\#(Self.peerEnvID)","name":"Mac mini"},"state":"online","enabled":true,"hidden":false}]}"#
        )

        bridge.recordedRPCs.removeAll()
        do {
            _ = try await client.performCanonicalRPCWithStructuredError(
                environmentID: Self.peerEnvID,
                method: "git_status",
                paramsJSON: #"{"cwd":"/srv/goat"}"#,
                clientRequestID: "cli-gate-1"
            )
            XCTFail("Expected remote_outdated refusal when host_status explicitly sets remotePanels: false")
        } catch let structured as LiveStructuredRPCError {
            XCTAssertEqual(structured.reason, "remote_outdated")
            XCTAssertTrue(structured.message.contains("Mac mini"))
        }
        XCTAssertTrue(bridge.recordedRPCs.isEmpty, "Blocked remote panel RPC must never reach wire")
    }

    // MARK: - 2. R-19B Remote Catalog Hydration, Card Metadata & Peer Subscriptions

    func testR19B_HydrateReadPageAndPlanPeerSubscriptionsEnforcePhoneOneHop() throws {
        let readPageJSON = """
        {
          "type": "page",
          "threadId": "thr-remote-77",
          "machine": { "nodeId": "\(Self.peerEnvID)", "name": "Mac mini" },
          "lines": [
            {
              "seq": 1,
              "type": "thread.created",
              "title": "Build 21 Audit",
              "projectId": "proj-1",
              "workspace": { "root": "/srv/goat", "worktreePath": "/srv/goat/.wt/b21", "branch": "feat/b21" },
              "engine": {
                "providerInstanceId": "antigravity",
                "modelSelection": {
                  "instanceId": "antigravity",
                  "model": "gemini-4-neon",
                  "options": [{ "id": "reasoningEffort", "value": "high" }]
                },
                "runtimeMode": "full-access"
              }
            },
            {
              "seq": 5,
              "type": "thread.changed",
              "title": "Build 21 Audit (Updated)"
            }
          ]
        }
        """
        let hydrated = try MobileWireRoutingBridge.hydrateReadPage(
            readPageJSON: readPageJSON,
            requestedNodeID: Self.hubEnvID,
            requestedThreadID: "thr-remote-77",
            machineNames: [Self.peerEnvID: "Mac mini"]
        )
        XCTAssertEqual(hydrated.machineNodeID, Self.peerEnvID)
        XCTAssertEqual(hydrated.machineDisplayName, "Mac mini")
        XCTAssertEqual(hydrated.title, "Build 21 Audit (Updated)")
        XCTAssertEqual(hydrated.providerInstanceID, "antigravity")
        XCTAssertEqual(hydrated.modelID, "gemini-4-neon")
        XCTAssertEqual(hydrated.workspaceCwd, "/srv/goat/.wt/b21")
        XCTAssertEqual(hydrated.branch, "feat/b21")

        // Older scroll-back page must NOT clobber newer title/engine (seq monotonicity).
        let olderPageJSON = #"{"type":"page","threadId":"thr-remote-77","lines":[{"seq":1,"type":"thread.created","title":"Old Title"}]}"#
        let older = try MobileWireRoutingBridge.hydrateReadPage(
            readPageJSON: olderPageJSON,
            requestedNodeID: Self.peerEnvID,
            requestedThreadID: "thr-remote-77"
        )
        let merged = MobileWireRoutingBridge.mergeHydratedMetadata(current: hydrated, incoming: older)
        XCTAssertEqual(merged.title, "Build 21 Audit (Updated)")

        // R-19B Peer subscription planner respects PairedPhoneOneHop (`phone_policy.rs`).
        let caps = try MobileWireRoutingBridge.parseRemoteSubscriptionCapabilities(
            fromHostStatusJSON: #"{"type":"host_status","remoteSettings":true,"remoteArtifacts":true,"remoteMemory":true,"remoteProjects":true}"#
        )
        let peers = [
            MobileWireRemoteFleetPeer(nodeID: Self.peerEnvID, displayName: "Mac mini", enabled: true, reachability: .reachable, isHub: false),
        ]
        let phonePlan = try MobileWireRoutingBridge.planPeerSubscriptions(
            transportEnvironmentID: Self.hubEnvID,
            peers: peers,
            capabilities: caps,
            requestedTopics: [.providers, .settings],
            activeSubscriptions: [],
            transportMode: .pairedPhoneOneHop
        )
        XCTAssertTrue(phonePlan.subscribe.isEmpty, "PairedPhoneOneHop must skip Hub-relayed subscribe_providers/settings")
        XCTAssertEqual(phonePlan.skipped.first?.reason, .phoneOneHopRequired)

        let hubPlan = try MobileWireRoutingBridge.planPeerSubscriptions(
            transportEnvironmentID: Self.hubEnvID,
            peers: peers,
            capabilities: caps,
            requestedTopics: [.providers],
            activeSubscriptions: [],
            transportMode: .hubRelayed
        )
        XCTAssertEqual(hubPlan.subscribe.count, 1)
        XCTAssertEqual(hubPlan.subscribe.first?.frameType, "subscribe_providers")
        XCTAssertTrue(hubPlan.subscribe.first?.wireJSON.contains(Self.peerEnvID) == true)

        let directFrames = try MobileWireRoutingBridge.planDirectPeerSubscriptions(
            peerNodeID: Self.peerEnvID,
            displayName: "Mac mini",
            requestedTopics: [.providers]
        )
        XCTAssertEqual(directFrames.count, 1)
        XCTAssertFalse(directFrames[0].wireJSON.contains("\"machine\""))
    }

    // MARK: - 3. R-20A ModelSwitch Plan & Sanitizer + R-20EF Seams

    func testR20A_ModelSwitchPreservesRealProviderAndSanitizesOptions() throws {
        let descriptorsJSON = """
        [
          {
            "id": "reasoningEffort",
            "type": "select",
            "role": "reasoning",
            "options": [
              { "id": "low", "label": "Low" },
              { "id": "high", "label": "High" }
            ]
          }
        ]
        """
        let requestedJSON = #"[{"id":"reasoningEffort","value":"high"},{"id":"unsupportedFlag","value":true}]"#
        let plan = try MobileWireRoutingBridge.planModelSwitch(
            targetModelID: "gemini-4-neon",
            targetProviderInstanceID: nil,
            priorProviderInstanceID: "antigravity",
            requestedOptionsJSON: requestedJSON,
            optionDescriptorsJSON: descriptorsJSON
        )
        XCTAssertEqual(plan.resolvedProviderInstanceID, "antigravity")
        XCTAssertTrue(plan.preservedPriorProviderInstanceID)
        XCTAssertEqual(plan.strippedOptionIDs, ["unsupportedFlag"])
        XCTAssertTrue(plan.modelSelectionJSON.contains("\"instanceId\":\"antigravity\""))

        // Refuses silent downgrade to "default" when neither target nor prior provider is supplied.
        XCTAssertThrowsError(try MobileWireRoutingBridge.planModelSwitch(
            targetModelID: "gemini-4-neon",
            targetProviderInstanceID: nil,
            priorProviderInstanceID: nil
        ))
    }

    func testR20EF_UsagePeerCollapseAndDeferredFoldedTurnRanges() throws {
        let collapse = MobileWireRoutingBridge.collapseUsageLimitPeers(
            peers: [
                MobileWireUsagePeerLimitCard(peerID: "p1", name: "Mac Studio", online: true, hasReading: true),
                MobileWireUsagePeerLimitCard(peerID: "p2", name: "Mini 1", online: true, hasReading: false),
                MobileWireUsagePeerLimitCard(peerID: "p3", name: "Linux 2", online: false, hasReading: false),
            ],
            scope: .fleet,
            localeTag: "en"
        )
        XCTAssertEqual(collapse.visiblePeers.map(\.peerID), ["p1"])
        XCTAssertEqual(collapse.collapsedCount, 2)
        XCTAssertEqual(collapse.collapsedOnlineCount, 1)
        XCTAssertEqual(collapse.collapsedOfflineCount, 1)

        let ranges = try MobileWireRoutingBridge.parseFoldedTurnRangesJSON(
            #"{"foldedTurns":[{"runId":"run-1","fromSeq":10,"toSeq":42}]}"#
        )
        XCTAssertEqual(ranges.count, 1)
        XCTAssertEqual(ranges[0].runID, "run-1")
        XCTAssertEqual(ranges[0].fromSeq, 10)
        XCTAssertEqual(ranges[0].toSeq, 42)
    }

    // MARK: - 4. Source Audit: Canonical `#if canImport(GoatClientCore)` FFI Wiring

    func testOwnedProductionSourcesWireCanonicalWave19And20RustFfiExports() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
        let bridgeSource = try String(
            contentsOf: root.appendingPathComponent("Sources/Core/Transport/MobileWireRoutingBridge.swift"),
            encoding: .utf8
        ) + "\n" + String(
            contentsOf: root.appendingPathComponent("Sources/Core/Transport/LiveGoatCoreClient+RemoteProviders.swift"),
            encoding: .utf8
        )
        for symbol in [
            "wireBuildRoutedRpcEnvelopeWithGates",
            "wireCheckRemoteCommandGate",
            "wireParseRemoteGateFlagsJson",
            "wireMethodSupportsRemoteMachine",
            "wireClassifyClientFrameMachineSupport",
            "wireParseRemoteThreadId",
            "wireEncodeRemoteThreadId",
            "wireValidatePhoneClientFrame",
            "remoteCatalogLookupCardMetadata",
            "remoteCatalogParseCardMetadataJson",
            "remoteCatalogHydrateReadPage",
            "remoteCatalogHydrateReadPageIntoIndexes",
            "remoteCatalogMergeHydratedMetadata",
            "remoteCatalogParseHostStatusCapabilities",
            "remoteCatalogPlanPeerSubscriptions",
            "remoteCatalogPlanDirectPeerSubscriptions",
            "modelSwitchPlan",
            "sanitizeModelOptions",
            "usageCollapseLimitPeers",
            "deferredParseFoldedTurnRangesJson",
        ] {
            XCTAssertTrue(bridgeSource.contains(symbol), "Expected canonical UniFFI export '\(symbol)' in MobileWireRoutingBridge.swift")
        }
    }
}
