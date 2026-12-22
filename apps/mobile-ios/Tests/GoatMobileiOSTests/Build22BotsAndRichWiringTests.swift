import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// Build 22 lane C: the stalled work dock and `bot_work_changed` (I-2), bot composer image paste (I-24), live HTML
/// `sendPrompt` (I-25), typed chat approvals and the bot API status card (I-28).
@MainActor
final class Build22BotsAndRichWiringTests: XCTestCase {
    nonisolated static let hubEnvID = "env-b22-hub"
    nonisolated static let botThreadID = "thr-goat"
    nonisolated static let stalledSince = "2026-12-22T00:00:00.000Z"

    // MARK: - Fixtures

    nonisolated static func workRow(
        state: String = "no_progress", since: String = stalledSince, threadID: String = "thr-w1", title: String = "Build Release"
    ) -> [String: Any] {
        ["workKey": title.lowercased(), "threadId": threadID, "title": title, "state": state, "since": since]
    }

    nonisolated static func stallLine(
        seq: Int = 1, threadID: String = "thr-w1", runID: String = "run-w1", at: String = stalledSince
    ) -> [String: Any] {
        [
            "v": 1, "seq": seq, "at": "2026-12-22T00:20:00.000Z", "type": "user.notified", "runId": NSNull(),
            "kind": "notice", "source": "watchdog", "text": "Build Release looks stuck.",
            "stall": ["threadId": threadID, "runId": runID, "lastActivityAt": at],
        ]
    }

    nonisolated static func json(_ object: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(object) }

    /// A paired, connected hub with the main bot `goat`, on a deterministic bridge.
    func connectedHub(
        _ bridge: FakeNativeClientBridge, trust: String = "owner", stallAlerts: Bool = true, stallStop: Bool = true
    ) async throws -> (client: LiveGoatCoreClient, socketID: String) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID, nodeID: String(repeating: "b2", count: 32), displayName: "Studio Hub",
                remoteNoisePubB64: Data(repeating: 0x22, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = bridge.openedSockets.first?.socketID ?? "sock-\(Self.hubEnvID)"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        var status: [String: Any] = ["type": "host_status"]
        if stallAlerts { status["botStallAlerts"] = true }
        if stallStop { status["botStallStop"] = true }
        for frame: [String: Any] in [
            ["type": "phone_hello", "environmentId": Self.hubEnvID, "label": "Studio Hub", "trustLevel": trust,
             "scopes": ["orchestration:read", "orchestration:operate", "settings:write"]],
            status,
            ["type": "bot_changed", "subId": "c", "bot": [
                "botId": "goat", "role": "main", "name": "GOAT", "purpose": "Main", "sessionThreadId": Self.botThreadID,
            ]],
            ["type": "cards_caught_up", "subId": "c"],
        ] {
            bridge.emitInboundFrame(environmentID: Self.hubEnvID, socketID: socketID, rawJSON: Self.json(frame))
        }
        await client.waitForDrainIdle()
        return (client, socketID)
    }

    func source(_ path: String) throws -> String {
        try String(contentsOf: NativeDesignGateTests.sourcesDirectory.appendingPathComponent(path), encoding: .utf8)
    }

    // MARK: - Wiring that was missing (red on 68bc2755d9)

    /// The dock read its client from a `WorkspaceViewModel` environment value no screen sets, so it never asked the host.
    func testHostedBotChatAsksTheHostForStalledWork() async throws {
        #if canImport(AppKit)
        let bridge = FakeNativeClientBridge()
        let asked = expectation(description: "list_bot_work")
        asked.assertForOverFulfill = false
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_bot_work":
                asked.fulfill()
                return (true, Self.json(["botWork": [Self.workRow()]]), nil)
            case "read_page": return (true, Self.json(["lines": [Self.stallLine()], "hasMore": false]), nil)
            default: return (true, "{}", nil)
            }
        }
        let (client, _) = try await connectedHub(bridge)
        let viewModel = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        viewModel.liveVoiceClient = client
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 390, height: 844), styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(
            rootView: GoatBotChatView(viewModel: viewModel).environment(\.goatPalette, .light)
        )
        window.layoutIfNeeded()
        defer { window.contentViewController = nil; window.close() }
        await fulfillment(of: [asked], timeout: 20)
        #else
        throw XCTSkip("Hosts the chat with NSHostingController")
        #endif
    }

    func testBotWorkChangedFrameIsHandled() throws {
        XCTAssertTrue(
            try source("Features/Bots/LiveGoatCoreClientFrames+BotSettings.swift").contains(#"case "bot_work_changed""#),
            "bot_work_changed must not fall through to the terminal frame handler"
        )
    }

    func testBotComposerWiresImagePaste() throws {
        let composer = try source("Features/Bots/Chat/GoatBotComposerViews.swift")
        XCTAssertTrue(composer.contains("ComposerTextEditor("), "a SwiftUI TextField cannot take pasted images")
        XCTAssertTrue(composer.contains("onPasteImages:"))
    }

    func testLiveHtmlFencePassesSendPrompt() throws {
        XCTAssertTrue(try source("Features/Threads/Detail/ThreadRichFenceRoute.swift").contains("onSendPrompt:"))
        XCTAssertTrue(try source("Features/Bots/Chat/GoatBotChatView.swift").contains("liveHtmlSendPrompt"))
    }

    func testTypedApprovalAndBotApiCardAreMounted() throws {
        XCTAssertTrue(try source("Features/Bots/Chat/GoatBotComposerViews.swift").contains("GoatBotChatApproval"))
        XCTAssertTrue(try source("Features/Settings/Bot/SettingsBotSettingsBuilders.swift").contains("queryBotApiStatus"))
        XCTAssertTrue(try source("Features/Settings/Bot/SettingsBotSettingsPages.swift").contains("SettingsBotApi"))
    }
}
