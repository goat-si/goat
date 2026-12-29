import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

@MainActor
private struct AsideSnapshotProviderSource: SettingsProviderEnvironmentServing {
    let environment: SettingsProviderEnvironment
    func load(environmentID: String) async throws -> SettingsProviderEnvironment { environment }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        AsyncThrowingStream { $0.yield(environment); $0.finish() }
    }
}

/// Opt-in Light + Dark headless snapshots for Aside Provider Accounts (`canAuthenticate == false`)
/// and Aside Stage 2 Model Picker with `providerSources` switcher pill.
@MainActor
final class AsideUxParitySnapshotTests: XCTestCase {
    func testWriteAsideUxParitySnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let asideAccount = SettingsProviderAccount(
            instanceID: "aside",
            driver: "aside",
            displayName: "Aside",
            enabled: true,
            installed: true,
            authStatus: "unauthenticated",
            authType: nil,
            email: nil,
            canLogout: false,
            canAuthenticate: false,
            documentationURL: "https://aside.com/docs",
            modelRoute: nil,
            status: "warning",
            message: "Run `aside login` or configure an API token in desktop Settings."
        )
        let codexAccount = SettingsProviderAccount(
            instanceID: "codex",
            driver: "codex",
            displayName: "Codex",
            enabled: true,
            installed: true,
            authStatus: "authenticated",
            authType: "oauth",
            email: "builder@goat.si",
            canLogout: true,
            canAuthenticate: true,
            documentationURL: nil,
            modelRoute: nil,
            status: "ready"
        )
        let environment = SettingsProviderEnvironment(
            id: "studio",
            label: "Mac Studio",
            canManageProviders: true,
            canMutateProviderInstance: true,
            canRefreshProviders: true,
            canRemoveAuthMethod: false,
            supportsProviderInstancePreconditions: false,
            providerInstances: [
                "aside": .object(["driver": .string("aside"), "config": .object([:])]),
                "codex": .object(["driver": .string("codex"), "config": .object([:])]),
            ],
            providers: [asideAccount, codexAccount]
        )
        let client = PreviewGoatCoreClient()
        client.providerAccounts.environment = environment

        let sources = [
            ComposerProviderModelSource(id: "opencodex", label: "OpenCodex", status: nil, remainingPercent: 82, available: true),
            ComposerProviderModelSource(id: "aside-free", label: "Aside Free", status: nil, remainingPercent: 100, available: true),
            ComposerProviderModelSource(id: "claude", label: "Claude", status: "expired", remainingPercent: nil, available: false),
        ]
        let pickerModels = [
            ComposerModelOption(
                id: "opencodex/gpt-5.4",
                displayName: "GPT-5.4",
                providerLabel: "Aside",
                providerInstanceID: "aside",
                subtitle: "OpenCodex",
                subProvider: "OpenCodex",
                providerSources: sources,
                providerDriver: "aside"
            ),
            ComposerModelOption(
                id: "opencodex/gpt-5.4-mini",
                displayName: "GPT-5.4 Mini",
                providerLabel: "Aside",
                providerInstanceID: "aside",
                subtitle: "OpenCodex",
                subProvider: "OpenCodex",
                providerSources: sources,
                providerDriver: "aside"
            ),
            ComposerModelOption(
                id: "aside/normal",
                displayName: "Aside Normal",
                providerLabel: "Aside",
                providerInstanceID: "aside",
                subtitle: "Aside Free",
                subProvider: "Aside Free",
                providerSources: sources,
                providerDriver: "aside"
            ),
            ComposerModelOption(
                id: "gpt-6-3-astra",
                displayName: "GPT-6.3 Astra",
                providerLabel: "Codex",
                providerInstanceID: "codex",
                providerDriver: "codex"
            ),
        ]

        struct PickerHost: View {
            @State var state: ComposerPickerState
            var body: some View {
                ComposerPickerStagesView(state: $state, onClose: {})
            }
        }

        let pageModel = SettingsProviderAccountsPageModel(
            available: ["studio"],
            selected: ["studio"],
            requested: nil,
            source: AsideSnapshotProviderSource(environment: environment)
        )
        await pageModel.load()

        for scheme in [ColorScheme.light, .dark] {
            let suffix = scheme == .dark ? "dark" : "light"
            let palette = GoatColorPalette.resolved(for: scheme)

            let settingsView = NavigationStack {
                SettingsProviderAccountsPage(
                    model: pageModel,
                    driver: nil,
                    instanceID: nil,
                    client: client,
                    canOpen: { _ in false },
                    onOpen: { _ in }
                )
            }
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .tint(palette.focus.color)
            try render(settingsView, size: CGSize(width: 390, height: 844), scheme: scheme,
                       to: directory.appendingPathComponent("ios-aside-settings-\(suffix).png"))

            let pickerState = ComposerPickerState(
                models: pickerModels,
                config: ComposerConfiguration(modelID: "opencodex/gpt-5.4", modelLabel: "GPT-5.4", providerInstanceID: "aside"),
                stage: .models
            )
            let pickerView = PickerHost(state: pickerState)
                .background(palette.sheet.color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .tint(palette.focus.color)
            try render(pickerView, size: CGSize(width: 390, height: 760), scheme: scheme,
                       to: directory.appendingPathComponent("ios-aside-model-picker-\(suffix).png"))
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { ctx in
            // A test window has no scene, so drawHierarchy would fail; layer.render captures the rendered SwiftUI tree.
            window.layer.render(in: ctx.cgContext)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
