import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// Opt-in Light + Dark headless SwiftUI `ImageRenderer` snapshots for Aside Provider Accounts
/// (`shareActiveThreadMcp` live read-only status + deduplicated setup guidance) and Aside Stage 2
/// Model Picker with `providerSources` switcher pill. Runs directly via `swift test` in 2-5s.
@MainActor
final class AsideUxParitySnapshotTests: XCTestCase {
    func testWriteAsideUxParitySnapshots() async throws {
        let env = ProcessInfo.processInfo.environment
        guard let path = env["GOAT_SNAPSHOT_DIR"] ?? env["TEST_RUNNER_GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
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
            message: AsideProviderPresentation.setupGuidanceEnglish,
            shareActiveThreadMcp: true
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
            canManageProviders: false,
            canMutateProviderInstance: false,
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

        for scheme in [ColorScheme.light, .dark] {
            let suffix = scheme == .dark ? "dark" : "light"
            let palette = GoatColorPalette.resolved(for: scheme)

            let settingsView = VStack(alignment: .leading, spacing: 14) {
                Text("Provider accounts")
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.top, 12)
                Text(environment.label)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
                VStack(alignment: .leading, spacing: 14) {
                    VStack(alignment: .leading, spacing: 12) {
                        SettingsProviderAccountHeader(provider: asideAccount)
                        SettingsProviderReadOnlyStatusRow(
                            environment: environment,
                            provider: asideAccount,
                            client: client,
                            onChange: {}
                        )
                        SettingsProviderAsideShareThreadRow(shareActiveThreadMcp: asideAccount.shareActiveThreadMcp)
                    }
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                    VStack(alignment: .leading, spacing: 12) {
                        SettingsProviderAccountHeader(provider: codexAccount)
                        SettingsProviderReadOnlyStatusRow(
                            environment: environment,
                            provider: codexAccount,
                            client: client,
                            onChange: {}
                        )
                    }
                }
                .padding(16)
                .background(
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .fill(palette.groupedCard.color)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
                Spacer(minLength: 0)
            }
            .padding(16)
            .frame(width: 390, height: 640, alignment: .topLeading)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.locale, Locale(identifier: "en"))
            try renderPNG(settingsView, size: CGSize(width: 390, height: 640), scheme: scheme,
                          to: directory.appendingPathComponent("headless-ios-aside-settings-\(suffix).png"))

            let pickerState = ComposerPickerState(
                models: pickerModels,
                config: ComposerConfiguration(modelID: "opencodex/gpt-5.4", modelLabel: "GPT-5.4", providerInstanceID: "aside"),
                stage: .models
            )
            let pickerView = PickerHost(state: pickerState)
                .frame(width: 390, height: 700)
                .background(palette.sheet.color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.locale, Locale(identifier: "en"))
            try renderPNG(pickerView, size: CGSize(width: 390, height: 700), scheme: scheme,
                          to: directory.appendingPathComponent("headless-ios-aside-model-picker-\(suffix).png"))
        }
    }

    private func renderPNG<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        #if canImport(AppKit)
        let hosting = NSHostingView(rootView: view)
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(
            contentRect: CGRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        hosting.layoutSubtreeIfNeeded()
        let width = Int(size.width * 2)
        let height = Int(size.height * 2)
        let rep = try XCTUnwrap(
            NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: width,
                pixelsHigh: height,
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            )
        )
        rep.size = size
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try data.write(to: url)
        window.orderOut(nil)
        #else
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image for \(url.lastPathComponent)")
        let destination = try XCTUnwrap(
            CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)
        )
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "PNG write failed: \(url.lastPathComponent)")
        #endif
    }
}
