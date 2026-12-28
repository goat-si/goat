import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Opt-in pictures of two Codex accounts in the picker, the rail and Settings, in both palettes. Set GOAT_SNAPSHOT_DIR to write them.
@MainActor
final class ProviderMultiAccountRenderTests: XCTestCase {
    private func model(_ id: String, _ name: String, _ label: String, _ instance: String, _ driver: String, accent: String? = nil, signIn: String? = nil) -> ComposerModelOption {
        ComposerModelOption(id: id, displayName: name, providerLabel: label, providerInstanceID: instance,
                            providerDriver: driver, providerAccentColor: accent, providerAccountLabel: signIn)
    }

    private var models: [ComposerModelOption] {
        [
            model("gpt-6", "GPT-6", "Codex", "codex", "codex", signIn: "a•••@gmail.com"),
            model("gpt-6-mini", "GPT-6 mini", "Codex", "codex", "codex", signIn: "a•••@gmail.com"),
            model("gpt-6", "GPT-6", "work", "work", "codex", accent: "#DB2777", signIn: "b•••@gmail.com"),
            model("gpt-6-mini", "GPT-6 mini", "work", "work", "codex", accent: "#DB2777", signIn: "b•••@gmail.com"),
            model("claude-opus-5", "Claude Opus 5", "Claude", "claudeAgent", "claudeAgent"),
            model("gemini-4", "Gemini 4", "company", "antigravity_company", "antigravity", accent: "#16A34A", signIn: "c•••@company.com"),
        ]
    }

    private func picker(_ stage: ComposerPickerStage, tab: ComposerProviderTab? = nil) -> some View {
        var state = ComposerPickerState(
            models: models, config: ComposerConfiguration(modelID: "gpt-6", modelLabel: "GPT-6", providerInstanceID: "work"),
            extras: ComposerPickerExtras(favoriteModelIDs: ["gpt-6", "gemini-4"]), stage: stage
        )
        if let tab { state.selectTab(tab) }
        return ComposerPickerStagesView(state: .constant(state)) {}
    }

    func testWriteMultiAccountPictures() async throws {
        try write("picker-account", height: 760) { self.picker(.models) }
        try write("picker-favorites", height: 760) { self.picker(.models, tab: .favorites) }
        try write("effort", height: 300) { self.picker(.effort) }
        let phrase = ComposerRailPhrase(config: ComposerConfiguration(modelID: "gpt-6", modelLabel: "GPT-6", providerInstanceID: "work"),
                                        supportsEffort: true, providerLabel: "work", model: models[2], models: models)
        try write("rail", height: 80) { ComposerRailPhraseView(phrase: phrase, isExpanded: true) }

        func account(_ id: String, _ driver: String, _ name: String?, _ email: String, accountName: String? = nil, accent: String? = nil) -> SettingsProviderAccount {
            SettingsProviderAccount(instanceID: id, driver: driver, displayName: name, enabled: true, installed: true, authStatus: "authenticated",
                authType: nil, email: email, canLogout: nil, canAuthenticate: false, documentationURL: nil, modelRoute: nil, status: "ready",
                accountName: accountName, accentColor: accent)
        }
        let accounts = [account("codex", "codex", nil, "anna@gmail.com", accountName: "a•••@gmail.com"),
                        account("codex-2", "codex", nil, "bob@gmail.com", accountName: "b•••@gmail.com", accent: "#DB2777"),
                        account("antigravity_company", "antigravity", "company", "carl@company.com", accent: "#16A34A")]
        for writable in [false, true] {
            let environment = SettingsProviderEnvironment(id: "mac", label: "MacBook Pro", canManageProviders: writable, canMutateProviderInstance: writable,
                canRefreshProviders: true, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
                providerInstances: Dictionary(uniqueKeysWithValues: accounts.map { ($0.instanceID, .object(["driver": .string($0.driver)])) }), providers: accounts)
            let page = SettingsProviderAccountsPageModel(available: ["mac"], selected: ["mac"], requested: nil, source: FixedEnvironment(environment: environment))
            await page.load()
            if writable {
                try write("add-empty", height: 520) {
                    List {
                        SettingsAddProviderAccount(environment: environment, client: PreviewGoatCoreClient(), onCreated: { _ in }, onChange: {}, startsAdding: true)
                    }
                }
            }
            if writable {
                let alike = ["codex", "codex-2", "codex-3"].map { account($0, "codex", nil, "anna@gmail.com", accountName: "a•••@gmail.com (\($0))") }
                try await writeAccounts("same-address", alike)
                let claude = SettingsProviderEnvironment(id: "mac", label: "MacBook Pro", canManageProviders: true, canMutateProviderInstance: true,
                    canRefreshProviders: true, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
                    providerInstances: [:], providers: [account("claudeAgent", "claudeAgent", nil, "anna@gmail.com")])
                try write("add-claude", height: 620) {
                    List {
                        SettingsAddProviderAccount(environment: claude, client: PreviewGoatCoreClient(), onCreated: { _ in }, onChange: {}, startsAdding: true)
                    }
                }
            }
            try write(writable ? "settings-writable" : "settings-read-only", height: 1100) {
                NavigationStack {
                    SettingsProviderAccountsPage(model: page, driver: nil, instanceID: nil, client: PreviewGoatCoreClient(), canOpen: { _ in false }, onOpen: { _ in })
                }
            }
        }
    }

    private func writeAccounts(_ name: String, _ accounts: [SettingsProviderAccount]) async throws {
        let environment = SettingsProviderEnvironment(id: "mac", label: "MacBook Pro", canManageProviders: true, canMutateProviderInstance: true,
            canRefreshProviders: true, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
            providerInstances: Dictionary(uniqueKeysWithValues: accounts.map { ($0.instanceID, .object(["driver": .string($0.driver)])) }), providers: accounts)
        let page = SettingsProviderAccountsPageModel(available: ["mac"], selected: ["mac"], requested: nil, source: FixedEnvironment(environment: environment))
        await page.load()
        try write(name, height: 1100) {
            NavigationStack {
                SettingsProviderAccountsPage(model: page, driver: nil, instanceID: nil, client: PreviewGoatCoreClient(), canOpen: { _ in false }, onOpen: { _ in })
            }
        }
    }

    private struct FixedEnvironment: SettingsProviderEnvironmentServing {
        let environment: SettingsProviderEnvironment
        func load(environmentID: String) async throws -> SettingsProviderEnvironment { environment }
        func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
            let environment = environment
            return AsyncThrowingStream { $0.yield(environment); $0.finish() }
        }
    }

    private func write(_ name: String, height: CGFloat, @ViewBuilder _ view: () -> some View) throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write the pictures")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme), size = CGSize(width: 402, height: height)
            let root = view().frame(width: size.width, height: size.height).background(palette.sheet.color)
                .environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
            let file = directory.appendingPathComponent("multi-account-\(name)-\(scheme == .dark ? "dark" : "light").png")
            #if canImport(UIKit)
            let window = UIWindow(frame: CGRect(origin: .zero, size: size))
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: root)
            window.makeKeyAndVisible()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.8))
            let format = UIGraphicsImageRendererFormat()
            format.scale = 2
            let image = UIGraphicsImageRenderer(size: size, format: format).image { window.layer.render(in: $0.cgContext) }
            try XCTUnwrap(image.pngData()).write(to: file)
            window.isHidden = true
            #elseif canImport(AppKit)
            let host = NSHostingView(rootView: root)
            host.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
            host.frame = CGRect(origin: .zero, size: size)
            let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.8))
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: file)
            window.close()
            #endif
        }
    }
}
