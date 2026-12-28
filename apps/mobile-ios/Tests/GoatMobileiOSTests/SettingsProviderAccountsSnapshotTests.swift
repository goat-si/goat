import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

@MainActor
private struct SnapshotProviderSource: SettingsProviderEnvironmentServing {
    let environment: SettingsProviderEnvironment?
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        guard let environment else { throw GoatCoreError.rpcFailure(message: "Preview connection unavailable") }
        return environment
    }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        let environment = try await load(environmentID: environmentID)
        return AsyncThrowingStream { $0.yield(environment); $0.finish() }
    }
}

/// Opt-in screenshots of provider account states in both palettes; follows SettingsHostSnapshotTests.
@MainActor
final class SettingsProviderAccountsSnapshotTests: XCTestCase {
    func testWriteProviderAccountsSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let client = PreviewGoatCoreClient()
        let full = try await client.loadProviderAccounts(environmentID: "studio")
        let limited = SettingsProviderEnvironment(id: full.id, label: full.label, canManageProviders: false,
            canMutateProviderInstance: false, canRefreshProviders: false, canRemoveAuthMethod: false,
            supportsProviderInstancePreconditions: full.supportsProviderInstancePreconditions,
            providerInstances: full.providerInstances, providers: full.providers)
        let waitingClient = PreviewGoatCoreClient()
        _ = try await waitingClient.startProviderAuth(environmentID: "studio", instanceID: "codex", methodID: nil)
        let waiting = try await waitingClient.loadProviderAccounts(environmentID: "studio")
        let signedInClient = PreviewGoatCoreClient()
        let flow = try await signedInClient.startProviderAuth(environmentID: "studio", instanceID: "codex", methodID: nil)
        _ = try await signedInClient.respondProviderAuth(environmentID: "studio", instanceID: "codex",
            flowID: try XCTUnwrap(flow.flowID), interactionID: "preview", response: .credentials([:]))
        let signedIn = try await signedInClient.loadProviderAccounts(environmentID: "studio")
        // Cursor and Gemini CLI are retired. An updated computer lists neither; an older one still lists the accounts it runs.
        func account(_ id: String, _ driver: String, _ name: String, signsIn: Bool = true) -> SettingsProviderAccount {
            SettingsProviderAccount(instanceID: id, driver: driver, displayName: name, enabled: true, installed: true,
                authStatus: "authenticated", authType: nil, email: nil, canLogout: signsIn, canAuthenticate: signsIn,
                documentationURL: nil, modelRoute: nil)
        }
        func computer(_ providers: [SettingsProviderAccount]) -> SettingsProviderEnvironment {
            SettingsProviderEnvironment(id: full.id, label: full.label, canManageProviders: true, canMutateProviderInstance: true,
                canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
                providerInstances: Dictionary(uniqueKeysWithValues: providers.map {
                    ($0.instanceID, .object(["driver": .string($0.driver), "config": .object([:])]))
                }), providers: providers)
        }
        let updated = computer([account("codex", "codex", "Codex"), account("claudeAgent", "claudeAgent", "Claude"),
                                account("antigravity", "antigravity", "Antigravity"), account("grok", "grok", "Grok")])
        let older = computer([account("cursor", "cursor", "Cursor"),
                              account("acpRegistry_gemini", "acpRegistry", "Gemini CLI", signsIn: false),
                              account("codex", "codex", "Codex")])
        XCTAssertEqual(SettingsProviderAccountPlan.drivers(in: updated), ["codex", "claudeAgent", "antigravity", "grok"])
        XCTAssertEqual(SettingsProviderAccountPlan.drivers(in: older), ["codex"])
        let fixtures: [(String, PreviewGoatCoreClient, SettingsProviderEnvironment?, [String], String?)] = [
            ("populated", client, full, ["studio"], nil), ("limited", client, limited, ["studio"], nil),
            ("empty", client, nil, [], nil), ("error", client, nil, ["studio"], nil),
            ("sign-in", waitingClient, waiting, ["studio"], nil), ("signed-in", signedInClient, signedIn, ["studio"], nil),
            ("requested", client, full, ["studio"], "studio"),
            ("retired-updated-computer", client, updated, ["studio"], nil),
            ("retired-older-computer", client, older, ["studio"], nil),
        ]
        for (name, fixtureClient, environment, ids, requested) in fixtures {
            let model = SettingsProviderAccountsPageModel(available: ids, selected: ids, requested: requested,
                                                           source: SnapshotProviderSource(environment: environment))
            await model.load()
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = NavigationStack {
                    SettingsProviderAccountsPage(model: model, driver: requested == nil ? nil : "codex", instanceID: nil, client: fixtureClient,
                                                 canOpen: { _ in false }, onOpen: { _ in })
                }.environment(\.goatPalette, palette).tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                try render(view, scheme: scheme, to: directory.appendingPathComponent("settings-provider-\(name)-\(suffix).png"))
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }
    #if canImport(UIKit)
    private func render<V: View>(_ view: V, scheme: ColorScheme, to url: URL) throws {
        let size = CGSize(width: 402, height: 1400)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller; window.makeKeyAndVisible()
        controller.view.frame = window.bounds; controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat(); format.scale = 2; format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
