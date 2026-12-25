import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless snapshot PNGs for PR evidence (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS Simulator run).
/// Renders through `UIHostingController` + `drawHierarchy` so text fields, scroll views and menus draw for real.
/// Without the variable (every CI and `swift test` run) the cases skip; nothing is written to the repository.
@MainActor
final class ComposerPickerSnapshotTests: XCTestCase {
    private let models = [
        ComposerModelOption(id: "claude-opus-4-6", displayName: "Claude Opus 4.6", providerLabel: "Anthropic"),
        ComposerModelOption(
            id: "claude-haiku-4-5",
            displayName: "Claude Haiku 4.5",
            providerLabel: "Anthropic",
            supportsReasoningEffort: false
        ),
        ComposerModelOption(id: "claude-sonnet-4-6", displayName: "Claude Sonnet 4.6", providerLabel: "Anthropic"),
        ComposerModelOption(
            id: "gpt-6-3-astra",
            displayName: "GPT-6.3 Astra",
            providerLabel: "OpenAI",
            optionDescriptors: [
                .select(
                    id: "serviceTier",
                    label: "Service Tier",
                    options: [
                        ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
                        ProviderOptionChoice(id: "fast", label: "Fast"),
                        ProviderOptionChoice(id: "ultrafast", label: "Ultrafast"),
                    ],
                    currentValue: "default"
                ),
                .boolean(id: "persistenceMode", label: "Persistence", currentValue: false),
            ]
        ),
        ComposerModelOption(id: "gpt-6-1-terra", displayName: "GPT-6.1 Terra", providerLabel: "OpenAI"),
        ComposerModelOption(id: "gpt-6-luna", displayName: "GPT-6 Luna", providerLabel: "OpenAI"),
        ComposerModelOption(id: "gemini-4-neon", displayName: "Gemini 4 Neon", providerLabel: "Google"),
        ComposerModelOption(id: "grok-5", displayName: "Grok 5", providerLabel: "xAI"),
    ]

    private var traits: [String: ComposerModelTraits] {
        [
            "gpt-6-3-astra": ComposerModelTraits(
                effortLevels: [.low, .medium, .high, .max],
                defaultEffort: .medium,
                isDefault: true
            ),
        ]
    }

    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func state(
        modelID: String,
        stage: ComposerPickerStage,
        selections: [ProviderOptionSelection] = [],
        favorites: Set<String> = []
    ) -> ComposerPickerState {
        let label = models.first { $0.id == modelID }?.displayName ?? modelID
        return ComposerPickerState(
            models: models,
            config: ComposerConfiguration(modelID: modelID, modelLabel: label, effort: .high, optionSelections: selections),
            traits: traits,
            extras: ComposerPickerExtras(favoriteModelIDs: favorites),
            stage: stage
        )
    }

    private struct Harness<Content: View>: View {
        let palette: GoatColorPalette
        let scheme: ColorScheme
        @ViewBuilder let content: () -> Content

        var body: some View {
            content()
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
        }
    }

    private struct PickerHost: View {
        @State var state: ComposerPickerState
        var body: some View {
            ComposerPickerStagesView(state: $state, onClose: {})
        }
    }

    func testWriteComposerPickerAndMediaStudioSnapshots() throws {
        let directory = try outputDirectory()
        #if canImport(UIKit)
        var written: [String] = []
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let shots: [(String, CGSize, AnyView)] = [
                (
                    "stage1-effort",
                    CGSize(width: 390, height: ComposerPickerLayout.effortStageHeight),
                    AnyView(PickerHost(state: state(modelID: "gpt-6-3-astra", stage: .effort, selections: [ProviderOptionSelection(id: "serviceTier", value: .string("fast"))])))
                ),
                (
                    "stage1-persistent",
                    CGSize(width: 390, height: ComposerPickerLayout.effortStageHeight),
                    AnyView(PickerHost(state: state(modelID: "gpt-6-3-astra", stage: .effort, selections: [ProviderOptionSelection(id: "persistenceMode", value: .bool(true))])))
                ),
                (
                    "stage1-zero-option",
                    CGSize(width: 390, height: ComposerPickerLayout.effortStageHeight),
                    AnyView(PickerHost(state: state(modelID: "claude-haiku-4-5", stage: .effort)))
                ),
                (
                    "stage2-models",
                    CGSize(width: 390, height: 760),
                    AnyView(
                        PickerHost(
                            state: state(
                                modelID: "gpt-6-3-astra",
                                stage: .models,
                                favorites: ["gpt-6-1-terra"]
                            )
                        )
                    )
                ),
                (
                    "composer-rail",
                    CGSize(width: 390, height: 132),
                    AnyView(
                        VStack(alignment: .leading, spacing: 0) {
                            ComposerRailPhraseView(
                                phrase: ComposerRailPhrase(
                                    config: ComposerConfiguration(modelID: "gpt-6-3-astra", modelLabel: "GPT-6.3 Astra", effort: .high),
                                    supportsEffort: true,
                                    providerLabel: "OpenAI"
                                ),
                                isExpanded: true
                            )
                            ComposerRailPhraseView(
                                phrase: ComposerRailPhrase(
                                    config: ComposerConfiguration(
                                        modelID: "gpt-6-3-astra",
                                        modelLabel: "GPT-6.3 Astra",
                                        effort: .high,
                                        optionSelections: [
                                            ProviderOptionSelection(id: "serviceTier", value: .string("fast")),
                                            ProviderOptionSelection(id: "persistenceMode", value: .bool(true)),
                                        ]
                                    ),
                                    descriptors: [
                                        .select(
                                            id: "serviceTier",
                                            label: "Service Tier",
                                            options: [
                                                ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
                                                ProviderOptionChoice(id: "fast", label: "Fast"),
                                            ],
                                            currentValue: "default"
                                        ),
                                        .boolean(id: "persistenceMode", label: "Persistence", currentValue: false),
                                    ],
                                    supportsEffort: true,
                                    providerLabel: "OpenAI"
                                ),
                                isExpanded: true
                            )
                            ComposerRailPhraseView(
                                phrase: ComposerRailPhrase(
                                    config: ComposerConfiguration(modelID: "claude-haiku-4-5", modelLabel: "Claude Haiku 4.5"),
                                    supportsEffort: false,
                                    providerLabel: "Anthropic"
                                ),
                                isExpanded: true
                            )
                        }
                        .padding(.horizontal, 12)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                        .background(palette.screen.color)
                    )
                ),
                (
                    "media-studio",
                    CGSize(width: 390, height: 760),
                    AnyView(
                        NavigationStack {
                            MediaStudioScreen(client: PreviewMediaStudioClient())
                        }
                    )
                ),
            ]
            for (name, size, view) in shots {
                let file = directory.appendingPathComponent("wave7a-\(name)-\(themeName)@2x.png")
                try render(Harness(palette: palette, scheme: scheme) { view }, size: size, scheme: scheme, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, 12)
        #else
        _ = directory
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        // A presented sheet has no status-bar inset; the test window would otherwise push content down.
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        // Let SwiftUI finish its first layout pass (GeometryReader widths, lazy rows) before drawing.
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            // Hostless xctest has no render server for drawHierarchy; CALayer rendering draws the SwiftUI layers directly.
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        let data = try XCTUnwrap(image.pngData())
        try data.write(to: url)
        window.isHidden = true
    }
    #endif
}
