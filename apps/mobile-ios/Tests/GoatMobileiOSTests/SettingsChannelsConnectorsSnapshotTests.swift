import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

@MainActor
final class SettingsChannelsConnectorsSnapshotTests: XCTestCase {
    func testWriteSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write snapshots")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let channelStates: [(String, SettingsBotChannelsSnapshot)] = [
            ("empty", .available(computer: "Studio", connections: [])),
            ("connected", .available(computer: "Studio", connections: [.init(id: "slack", platform: .slack, name: "Slack", status: "connected", linkedUsers: [.init(id: "user", displayName: "Sample user", goatAccountID: "account")], mode: "oauthManaged", authMode: "linked", runtimeMode: "full-access", inboundDirect: false, outboundDirect: false, bindings: [.init(scopeID: "C12345678", botID: "bot")])])),
            ("offline", .offline(computer: "Studio")),
            ("unpaired", .noComputer),
        ]
        var pages: [(String, AnyView)] = []
        for (name, state) in channelStates {
            let model = SettingsBotChannelsModel(load: { state })
            await model.refresh()
            pages.append(("channels-\(name)", AnyView(NavigationStack { SettingsBotChannelsPage(model: model) })))
        }
        for (name, state) in [("empty", SettingsBotConnectorsSnapshot.available(connectors: [])), ("unpaired", .noComputer)] {
            let model = SettingsBotConnectorsModel(load: { state }, canOpen: { _ in false }, onOpen: { _ in })
            await model.refresh()
            pages.append(("connectors-\(name)", AnyView(NavigationStack { SettingsBotConnectorsPage(model: model) })))
        }
        let legacyOptions = SettingsSlackToolOptIns(members: true, history: true, search: false, historyChannelIDs: ["C12345678"])
        let legacy = SettingsLegacySlackConfiguration(connectionID: "slack", hasAppToken: true, hasBotToken: true, status: "connected", teamID: "TEAM", botUserID: "BOT", authMode: "linked", runtimeMode: "full-access", linkedUsers: [], toolOptIns: legacyOptions)
        let extraChannelStates: [(String, SettingsBotChannelsSnapshot)] = [
            ("legacy-desktop", .legacySlack(.desktopOnly(computer: "Studio"))),
            ("legacy-connected", .legacySlack(.ready(computer: "Studio", config: legacy))),
            ("legacy-unsupported", .legacySlack(.unsupported(computer: "Studio"))),
        ]
        for (name, state) in extraChannelStates {
            let model = SettingsBotChannelsModel(load: { state })
            await model.refresh()
            pages.append(("channels-\(name)", AnyView(NavigationStack { SettingsBotChannelsPage(model: model) })))
        }
        let client = PreviewGoatCoreClient()
        let populated = SettingsBotConnectorsModel(load: { try await client.loadBotSettingsConnectors() }, canOpen: { _ in false }, onOpen: { _ in })
        await populated.refresh()
        pages.append(("connectors-populated", AnyView(NavigationStack { SettingsBotConnectorsPage(model: populated) })))
        let brokenChannels = SettingsBotChannelsModel(load: { throw GoatCoreError.rpcFailure(message: "Unavailable") })
        await brokenChannels.refresh()
        pages.append(("channels-error", AnyView(NavigationStack { SettingsBotChannelsPage(model: brokenChannels) })))
        let brokenConnectors = SettingsBotConnectorsModel(load: { throw GoatCoreError.rpcFailure(message: "Unavailable") }, canOpen: { _ in false }, onOpen: { _ in })
        await brokenConnectors.refresh()
        pages.append(("connectors-error", AnyView(NavigationStack { SettingsBotConnectorsPage(model: brokenConnectors) })))
        let approval = SettingsConnectorApproval(id: "approval", hash: "fixture", connectorID: "mail", origin: .init(threadID: "thread", botName: "Helper", role: "subagent", depth: 1), details: .draft(from: "Owner", to: ["recipient@example.invalid"], cc: [], bcc: [], subject: "Draft", body: "Preview", attachmentNames: []))
        let grant = SettingsConnectorGrant(id: "grant", accountID: "account", connectorID: "mail", action: "send", recipientOrTarget: "recipient@example.invalid")
        let channel = SettingsConnectorBuiltIn(platform: "slack", displayName: "Slack", connected: true)
        let snapshot = SettingsBotConnectorsSnapshot.detailed(connectors: [.init(id: "mail", displayName: "Mail", enabled: true, onboardingState: "needs_auth", health: "needs_auth", oauthSupported: true)], bots: [.init(id: "bot", name: "GOAT Bot", defaultAccess: .readWrite, connectorAccess: [:])], grants: [grant], approvals: [approval], builtIns: [channel], catalog: .empty)
        let populatedDetails = SettingsBotConnectorsModel(load: { snapshot }, canOpen: { _ in true }, onOpen: { _ in })
        await populatedDetails.refresh()
        pages.append(("connectors-details", AnyView(NavigationStack { SettingsBotConnectorsPage(model: populatedDetails) })))
        let loadingChannels = SettingsBotChannelsModel(load: {
            let stream = AsyncStream<SettingsBotChannelsSnapshot> { _ in }
            for await state in stream { return state }
            throw CancellationError()
        })
        pages.append(("channels-loading", AnyView(NavigationStack { SettingsBotChannelsPage(model: loadingChannels) })))
        let loadingConnectors = SettingsBotConnectorsModel(load: {
            let stream = AsyncStream<SettingsBotConnectorsSnapshot> { _ in }
            for await state in stream { return state }
            throw CancellationError()
        }, canOpen: { _ in false }, onOpen: { _ in })
        pages.append(("connectors-loading", AnyView(NavigationStack { SettingsBotConnectorsPage(model: loadingConnectors) })))
        for (name, page) in pages {
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let controller = UIHostingController(rootView: page.environment(\.goatPalette, palette).tint(palette.focus.color))
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let size = CGSize(width: 402, height: 1400)
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.layoutIfNeeded()
                // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
                try? await Task.sleep(for: .milliseconds(600))
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                format.opaque = true
                let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                    controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
                }
                let suffix = scheme == .dark ? "dark" : "light"
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("\(name)-\(suffix).png"))
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
