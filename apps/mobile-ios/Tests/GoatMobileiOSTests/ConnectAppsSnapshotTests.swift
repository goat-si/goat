import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless pictures of Connect Apps and the Bots header. Skips unless GOAT_SNAPSHOT_DIR is set.
@MainActor
final class ConnectAppsSnapshotTests: XCTestCase {
    #if canImport(UIKit)
    private typealias F = ConnectAppsFixtures
    private typealias Transfer = SettingsGoogleAITransfer
    private struct Shot {
        let name: String
        let view: AnyView
        var width: CGFloat = 393
        var height: CGFloat = 852
        var type: DynamicTypeSize = .large
    }

    private final class Studio: SettingsConnectorComputersServing, @unchecked Sendable {
        let snapshot: SettingsBotConnectorsSnapshot
        let connected: Bool
        init(_ snapshot: SettingsBotConnectorsSnapshot, connected: Bool) { self.snapshot = snapshot; self.connected = connected }
        func connectorComputers() async throws -> [SettingsConnectorComputer]? {
            [.init(id: "studio", label: "민지의 맥 스튜디오", connected: connected), .init(id: "laptop", label: "MacBook Pro", connected: true)]
        }
        func loadConnectors(environmentID: String) async throws -> SettingsBotConnectorsSnapshot {
            guard connected else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
            return snapshot
        }
        func setConnectorEnabled(environmentID: String, id: String, enabled: Bool) async throws {}
        func performConnectorAction(environmentID: String, _ action: SettingsConnectorAction) async throws -> URL? { nil }
    }

    private func model(_ snapshot: SettingsBotConnectorsSnapshot, connected: Bool = true) async -> SettingsBotConnectorsModel {
        let flow = SettingsConnectorSignInFlow(consent: ConnectAppsGoogleConsentStore(defaults: UserDefaults(suiteName: "connect-apps-pictures")!))
        let model = SettingsBotConnectorsModel(
            load: { snapshot }, canOpen: { _ in true }, onOpen: { _ in }, computerService: Studio(snapshot, connected: connected),
            preferredComputerID: "studio", signIn: flow
        )
        await model.refresh()
        return model
    }

    private func fresh(_ id: String, _ name: String) -> SettingsBotConnector { F.connector(id, name: name, state: "needs_auth", health: "needs_auth") }

    private var mixed: SettingsBotConnectorsSnapshot {
        F.snapshot([
            F.connector("gmail", name: "Gmail", accounts: [F.account(email: "minji.kim.long.address@studio-example.invalid")]),
            F.connector("notion", name: "Notion", accounts: [F.account(needsSignIn: true)]),
            F.connector("linear", name: "Linear", health: "unreachable", detail: "The app did not answer."),
            fresh("google-calendar", "Google Calendar"), fresh("supabase", "Supabase"),
        ], channels: ["slack"])
    }

    private func list(_ model: SettingsBotConnectorsModel, query: String = "", installed: Bool = false) -> AnyView {
        AnyView(ConnectAppsSheet(model: model, openSettings: { _ in }, query: query, showsInstalled: installed, refreshesOnAppear: false))
    }

    private func consent(_ model: SettingsBotConnectorsModel, _ transfer: Transfer, ticked: Bool = false) -> AnyView {
        AnyView(ConnectAppsGoogleConsentSheet(
            model: model, connectorID: "google-calendar", transfer: transfer, signsIn: true, onChangeAI: {}, startsTicked: ticked
        ))
    }

    private func connectAppsShots() async -> [Shot] {
        let catalog = await model(F.snapshot([fresh("google-calendar", "Google Calendar"), fresh("notion", "Notion")]))
        let states = await model(mixed)
        let cancelled = await model(mixed)
        cancelled.signIn.activity["supabase"] = .cancelled
        cancelled.signIn.notice = .init(kind: .cancelled, connectorID: "supabase", name: "Supabase")
        let connecting = await model(mixed)
        connecting.signIn.activity["supabase"] = .connecting
        let older = await model(F.olderComputer())
        let empty = await model(.detailed(connectors: [], bots: [], grants: [], approvals: [], builtIns: [], catalog: .empty))
        let offline = await model(mixed, connected: false)
        let unpaired = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in true }, onOpen: { _ in })
        await unpaired.refresh()
        let loading = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in true }, onOpen: { _ in })
        let allow = await model(F.snapshot([F.connector("notion", name: "Notion", state: "needs_reconsent")], reviewTools: ["notion": ["search", "create_page", "update_page"]]))
        let plus = Transfer(policy: .personalPlan, providerID: "codex")
        let key = Transfer(policy: .blocked, reason: "gemini_api_key_unverified_billing", providerID: "antigravity", providerInstanceID: "i", fingerprint: "f", canAttestPaidKey: true)
        let address = try! SettingsConnectorSignInAddress(URL(string: "https://auth.example.invalid/a?state=s"))
        let attempt = SettingsConnectorSignInAttempt(connectorID: "notion", name: "Notion", computerID: "studio", address: address, accountID: nil, wasSignedIn: false, isGuided: true)
        func page(_ model: SettingsBotConnectorsModel, _ page: ConnectAppsPage) -> AnyView {
            AnyView(ConnectAppsPageView(model: model, page: page, canOpenSettings: true, leaveAnd: { _ in }, act: { _ in }, openSettings: { _ in }))
        }
        return [
            Shot(name: "apps-catalog", view: list(catalog)), Shot(name: "apps-catalog-long", view: list(catalog), height: 1700),
            Shot(name: "apps-older-computer", view: list(older), height: 1500),
            Shot(name: "connectors-older-computer", view: AnyView(NavigationStack { SettingsBotConnectorsPage(model: older) }), height: 1200),
            Shot(name: "apps-states", view: list(states)), Shot(name: "apps-connected", view: list(states, installed: true)),
            Shot(name: "apps-search", view: list(states, query: "구")), Shot(name: "apps-no-result", view: list(states, query: "zzz")),
            Shot(name: "apps-cancelled", view: list(cancelled)), Shot(name: "apps-connecting", view: list(connecting)),
            Shot(name: "apps-empty", view: list(empty)), Shot(name: "apps-offline", view: list(offline)),
            Shot(name: "apps-unpaired", view: list(unpaired)), Shot(name: "apps-loading", view: list(loading)),
            Shot(name: "apps-large-text", view: list(states), type: .accessibility3),
            Shot(name: "apps-detail", view: page(states, .detail("gmail"))), Shot(name: "apps-add", view: page(catalog, .addOnComputer("linear"))),
            Shot(name: "google-personal", view: consent(states, plus)), Shot(name: "google-personal-ticked", view: consent(states, plus, ticked: true)),
            Shot(name: "google-commercial", view: consent(states, Transfer(policy: .commercial, providerID: "claudeAgent"))),
            Shot(name: "google-free-key", view: consent(states, key)),
            Shot(name: "google-blocked", view: consent(states, Transfer(policy: .blocked, reason: "unverified_provider_training_policy", providerID: "cursor"))),
            Shot(name: "google-personal-large", view: consent(states, plus), type: .accessibility3),
            Shot(name: "google-setup", view: AnyView(ConnectAppsGoogleSetupSheet(model: states, connectorID: "google-calendar", name: "Google Calendar"))),
            Shot(name: "sign-in-guide", view: AnyView(ConnectAppsSignInGuideSheet(model: states, attempt: attempt))),
            Shot(name: "allow-tools", view: AnyView(ConnectAppsAllowToolsSheet(model: allow, connectorID: "notion", name: "Notion"))),
        ]
    }

    private func botsShots(_ prefix: String) async -> [Shot] {
        let base = PreviewGoatCoreFixtures.sampleSnapshot
        let names = ["Studio", "MacBook Pro", "민지의 아주 긴 이름을 가진 맥 스튜디오"]
        let machines = (0..<21).map { index in
            MachineSummary(id: "m\(index)", name: index < names.count ? names[index] : "Machine \(index)", transportLabel: "", status: index == 20 ? .offline : .online, activeThreadCount: 0)
        }
        func bots(on machine: String) -> [BotRosterItem] { ["GOAT", "Research", "Writer", "Release"].enumerated().map { index, name in
            BotRosterItem(id: index == 0 ? "bot-main" : "b\(index)", name: name, roleSummary: "Helps with reviews", machineID: machine, activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil)
        } }
        var shots: [Shot] = []
        for (label, picked) in [("all", nil), ("one", "m1"), ("long", "m2")] as [(String, String?)] {
            let snapshot = WorkspaceSnapshot(
                accountInitials: base.accountInitials, activeMachine: machines[0], machines: machines, bots: bots(on: picked ?? "m0"),
                threads: [], inboxItems: [], librarySections: base.librarySections
            )
            // Its own storage, so one picture does not pick a machine for the next.
            let fleet = FleetUIStore(defaults: UserDefaults(suiteName: "connect-apps-pictures-" + label)!)
            fleet.select(picked)
            let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(snapshot: snapshot), identity: .preview, fleetUI: fleet)
            GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
            await workspace.refresh()
            let view = AnyView(BotsTabView(workspace: workspace))
            shots.append(Shot(name: "\(prefix)-\(label)-393", view: view))
            shots.append(Shot(name: "\(prefix)-\(label)-375", view: view, width: 375, height: 667))
            shots.append(Shot(name: "\(prefix)-\(label)-320-large", view: view, width: 320, height: 568, type: .accessibility3))
            shots.append(Shot(name: "\(prefix)-\(label)-375-large", view: view, width: 375, height: 667, type: .accessibility3))
        }
        return shots
    }

    private func render(_ shot: Shot, language: String, scheme: ColorScheme) async throws -> Data {
        let palette = GoatColorPalette.resolved(for: scheme)
        let root = shot.view
            .environment(\.goatPalette, palette).environment(\.locale, Locale(identifier: language)).environment(\.colorScheme, scheme)
            .dynamicTypeSize(shot.type).background(palette.sheet.color)
        let controller = UIHostingController(rootView: root)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let size = CGSize(width: shot.width, height: shot.height)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
        try await Task.sleep(for: .milliseconds(350))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            // Drawing the hierarchy stays black without a host app. Layers leave the glass behind the header out.
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        window.isHidden = true
        return try XCTUnwrap(image.pngData())
    }
    #endif

    func testWritePictures() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else { throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write pictures") }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let shots = await connectAppsShots() + botsShots("bots")
        for shot in shots {
            for language in ["ko", "en"] {
                for scheme in [ColorScheme.light, .dark] {
                    let data = try await render(shot, language: language, scheme: scheme)
                    try data.write(to: directory.appendingPathComponent("\(shot.name)-\(language)-\(scheme == .dark ? "dark" : "light").png"))
                }
            }
        }
        #else
        throw XCTSkip("Pictures need UIKit")
        #endif
    }
}
