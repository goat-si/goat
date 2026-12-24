import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN picker truth at 65516bca12: runtime rows, descriptor-derived speed and options, hidden Build/Plan,
/// and apply-on-tap (thread-settings-options.ts, thread-settings-traits-model.ts, ThreadSettingsControls.tsx).
final class S8PickerTruthTests: XCTestCase {
    func testRuntimeRowsMatchWireLabelsDescriptionsOrderAndDefaultToFullAccess() {
        let rows = ComposerRuntimeOptions.choices(for: nil)
        XCTAssertEqual(rows.map(\.mode), [.approvalRequired, .autoAcceptEdits, .auto, .fullAccess])
        XCTAssertEqual(
            rows.map(\.mode.rawValue),
            ["approval-required", "auto-accept-edits", "auto", "full-access"]
        )
        XCTAssertEqual(rows.map(\.label), ["Supervised", "Auto-accept edits", "Auto", "Full access"])
        XCTAssertEqual(
            rows.map(\.description),
            [
                "Ask before commands and file changes.",
                "Auto-approve edits, ask before other actions.",
                "Supported providers approve routine actions; others still ask.",
                "Allow commands and edits without prompts.",
            ]
        )
        XCTAssertEqual(ComposerConfiguration().runtimeMode, .fullAccess)
        XCTAssertEqual(ComposerInteractionMode.build.rawValue, "default")
        XCTAssertEqual(ComposerInteractionMode.build.label, "Build")
        XCTAssertEqual(ComposerInteractionMode.plan.rawValue, "plan")
        XCTAssertEqual(ComposerInteractionMode.plan.label, "Plan")
        XCTAssertFalse(ComposerPlanMode.isEnabled)
    }

    func testSupportedRuntimeModesFilterInCanonicalOrderAndSnapOnlyWhenUpdateIsAllowed() {
        let unrestricted = ComposerModelOption(id: "plain", displayName: "Plain", providerLabel: "OpenAI")
        XCTAssertEqual(
            ComposerRuntimeOptions.choices(for: unrestricted).map(\.mode),
            ComposerRuntimeOptions.choices(for: nil).map(\.mode),
            "An empty supported list means all four rows"
        )

        let limited = ComposerModelOption(
            id: "limited",
            displayName: "Limited",
            providerLabel: "OpenAI",
            supportedRuntimeModes: [.fullAccess, .auto]
        )
        let choices = ComposerRuntimeOptions.choices(for: limited)
        XCTAssertEqual(choices.map(\.mode), [.auto, .fullAccess])
        XCTAssertEqual(
            ComposerRuntimeOptions.displayed(current: .approvalRequired, choices: choices, canUpdate: true),
            .auto,
            "A mode the model dropped snaps to the first remaining row"
        )
        XCTAssertEqual(
            ComposerRuntimeOptions.displayed(current: .approvalRequired, choices: choices, canUpdate: false),
            .approvalRequired,
            "A read-only runtime stays put"
        )
        XCTAssertEqual(
            ComposerRuntimeOptions.displayed(current: .fullAccess, choices: choices, canUpdate: true),
            .fullAccess
        )
    }

    func testSourcesBanInventedExecutionModeAndItsCopy() throws {
        let joined = try swiftSources(under: sourcesRoot()).map(\.text).joined(separator: "\n")
        XCTAssertFalse(joined.contains("AgentExecutionMode"))
        XCTAssertFalse(joined.contains("Run approved tools directly"))
        XCTAssertFalse(joined.contains("Confirm each edit and command"))

        let sheet = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Threads/Detail/ComposerModelPickerSheet.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(sheet.contains("onDisappear"), "Settings apply on tap, not when the sheet disappears")
        XCTAssertFalse(sheet.contains("func commit"))
    }

    func testSpeedDerivesFromServiceTierFastModeOrNothing() {
        let tier = ProviderOptionDescriptor.select(
            id: "serviceTier",
            label: "Service Tier",
            options: [
                ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
                ProviderOptionChoice(id: "fast", label: "Fast", description: "1.5x faster"),
                ProviderOptionChoice(id: "ultrafast", label: "Ultrafast", description: "Even faster, more expensive"),
            ],
            currentValue: "default"
        )
        let fromSelection = ComposerSpeedMenuModel.derive(
            descriptors: [tier],
            selections: [ProviderOptionSelection(id: "serviceTier", value: .string("ultrafast"))]
        )
        XCTAssertEqual(fromSelection?.choices.map(\.label), ["Standard", "Fast", "Ultrafast"])
        XCTAssertEqual(fromSelection?.choices.map(\.description), [nil, "1.5x faster", "Even faster, more expensive"])
        XCTAssertEqual(fromSelection?.level, .ultrafast)
        XCTAssertEqual(fromSelection?.level.boltCount, 2)
        XCTAssertEqual(fromSelection?.change(for: "fast"), ProviderOptionSelection(id: "serviceTier", value: .string("fast")))
        XCTAssertNil(fromSelection?.change(for: "warp"))

        let fastMode = ProviderOptionDescriptor.boolean(id: "fastMode", label: "Fast Mode", currentValue: true)
        let synthesized = ComposerSpeedMenuModel.derive(descriptors: [fastMode], selections: [])
        XCTAssertEqual(synthesized?.choices.map(\.label), ["Standard", "Fast"])
        XCTAssertEqual(synthesized?.choices.map(\.description), [nil, nil])
        XCTAssertEqual(synthesized?.level, .fast)
        XCTAssertEqual(synthesized?.level.boltCount, 1)
        XCTAssertEqual(
            synthesized?.change(for: "standard"),
            ProviderOptionSelection(id: "fastMode", value: .bool(false))
        )

        let unset = ProviderOptionDescriptor.boolean(id: "fastMode", label: "Fast Mode", currentValue: nil)
        XCTAssertEqual(ComposerSpeedMenuModel.derive(descriptors: [unset], selections: [])?.level, .standard)

        let notATier = ProviderOptionDescriptor.select(
            id: "serviceTier",
            label: "Service Tier",
            options: [ProviderOptionChoice(id: "priority", label: "Priority")],
            currentValue: "priority"
        )
        XCTAssertNil(ComposerSpeedMenuModel.derive(descriptors: [notATier], selections: []))
        let context = ProviderOptionDescriptor.select(
            id: "contextWindow",
            label: "Context window",
            options: [
                ProviderOptionChoice(id: "200k", label: "200K", isDefault: true),
                ProviderOptionChoice(id: "1m", label: "1M"),
            ],
            currentValue: "200k"
        )
        XCTAssertNil(ComposerSpeedMenuModel.derive(descriptors: [context], selections: []))
    }

    func testOptionsSummaryJoinsTwoNonDefaultSelectLabels() {
        let context = ProviderOptionDescriptor.select(
            id: "contextWindow",
            label: "Context window",
            options: [
                ProviderOptionChoice(id: "200k", label: "200K", isDefault: true),
                ProviderOptionChoice(id: "1m", label: "1M"),
            ],
            currentValue: "1m"
        )
        let access = ProviderOptionDescriptor.select(
            id: "cyberAccessProgram",
            label: "Access program",
            options: [
                ProviderOptionChoice(id: "standard", label: "Standard", isDefault: true),
                ProviderOptionChoice(id: "trusted", label: "Trusted"),
            ],
            currentValue: "trusted"
        )
        let third = ProviderOptionDescriptor.select(
            id: "thinking",
            label: "Thinking",
            options: [
                ProviderOptionChoice(id: "off", label: "Off", isDefault: true),
                ProviderOptionChoice(id: "on", label: "On"),
            ],
            currentValue: "on",
            role: .reasoning
        )
        XCTAssertEqual(third.role, .reasoning)
        let summary = ComposerProviderOptions.optionsSummary(descriptors: [context, access, third], selections: [])
        XCTAssertEqual(summary, "1M · Trusted")
        XCTAssertEqual(ComposerProviderOptions.footerLabel(for: summary), "1M · Trusted")

        let defaults = ProviderOptionDescriptor.select(
            id: "contextWindow",
            label: "Context window",
            options: [
                ProviderOptionChoice(id: "200k", label: "200K", isDefault: true),
                ProviderOptionChoice(id: "1m", label: "1M"),
            ],
            currentValue: "200k"
        )
        let quiet = ComposerProviderOptions.optionsSummary(descriptors: [defaults], selections: [])
        XCTAssertEqual(quiet, "")
        XCTAssertEqual(ComposerProviderOptions.footerLabel(for: quiet), "Options")
    }

    func testBuildPlanRowStaysHiddenWhilePlanModeIsOff() {
        XCTAssertFalse(ComposerPlanMode.isEnabled)
        let model = ComposerModelOption(
            id: "claude",
            displayName: "Claude Opus 4.6",
            providerLabel: "Anthropic",
            showsInteractionModeToggle: true
        )
        let state = ComposerPickerState(
            models: [model],
            config: ComposerConfiguration(modelID: "claude", modelLabel: "Claude Opus 4.6", interactionMode: .plan)
        )
        XCTAssertFalse(state.showsInteractionMode)
        XCTAssertFalse(ComposerProviderOptions.showsInteractionMode(for: model))
    }

    func testRailKeepsTheEffortWordUntilPersistenceReplacesIt() {
        let persistence = ProviderOptionDescriptor.boolean(id: "persistenceMode", label: "Persistence", currentValue: false)
        let fast = ProviderOptionDescriptor.boolean(id: "fastMode", label: "Fast Mode", currentValue: false)
        let base = ComposerConfiguration(modelID: "claude", modelLabel: "Claude Opus 4.6", effort: .high)
        let plain = ComposerRailPhrase(
            config: base,
            descriptors: [persistence, fast],
            supportsEffort: true,
            providerLabel: "Anthropic"
        )
        XCTAssertEqual(plain.effortLabel, "High")
        XCTAssertEqual(plain.boltCount, 0)
        XCTAssertFalse(plain.isPersistent)

        var persistentFast = base
        persistentFast.optionSelections = [
            ProviderOptionSelection(id: "persistenceMode", value: .bool(true)),
            ProviderOptionSelection(id: "fastMode", value: .bool(true)),
        ]
        let replaced = ComposerRailPhrase(
            config: persistentFast,
            descriptors: [persistence, fast],
            supportsEffort: true,
            providerLabel: "Anthropic"
        )
        XCTAssertEqual(replaced.effortLabel, "∞")
        XCTAssertEqual(replaced.boltCount, 1)
        XCTAssertTrue(replaced.isPersistent)
        XCTAssertFalse(replaced.accessibilityLabel.contains("mode"))
    }

    @MainActor
    func testApplyOnTapRecordsEachChangeWithoutDismissOrCommit() async {
        let client = TestGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await viewModel.load()
        viewModel.isModelPickerPresented = true

        let gptTier = ProviderOptionDescriptor.select(
            id: "serviceTier",
            label: "Service Tier",
            options: [
                ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
                ProviderOptionChoice(id: "fast", label: "Fast", description: "1.5x faster"),
                ProviderOptionChoice(id: "ultrafast", label: "Ultrafast"),
            ],
            currentValue: "default"
        )
        let context = ProviderOptionDescriptor.select(
            id: "contextWindow",
            label: "Context window",
            options: [
                ProviderOptionChoice(id: "200k", label: "200K", isDefault: true),
                ProviderOptionChoice(id: "1m", label: "1M"),
            ],
            currentValue: "200k"
        )
        let models = [
            ComposerModelOption(
                id: "gpt",
                displayName: "GPT-6.3 Astra",
                providerLabel: "OpenAI",
                optionDescriptors: [gptTier, context]
            ),
            ComposerModelOption(
                id: "claude",
                displayName: "Claude Opus 4.6",
                providerLabel: "Anthropic",
                optionDescriptors: [
                    ProviderOptionDescriptor.boolean(id: "fastMode", label: "Fast Mode", currentValue: false),
                    ProviderOptionDescriptor.boolean(id: "persistenceMode", label: "Persistence", currentValue: false),
                ],
                supportedRuntimeModes: [.approvalRequired, .fullAccess],
                showsInteractionModeToggle: true
            ),
        ]
        var session = ComposerPickerSession(
            models: models,
            config: ComposerConfiguration(modelID: "gpt", modelLabel: "GPT-6.3 Astra", effort: .high),
            traits: ["gpt": ComposerModelTraits(effortLevels: ReasoningEffortLevel.allCases, defaultEffort: .high)]
        )

        func tap(_ mutate: (inout ComposerPickerState) -> Void) async {
            var next = session.state
            mutate(&next)
            if let config = session.update(next) {
                await viewModel.updateComposerConfiguration(config)
            }
        }

        await tap { $0.setEffort(.medium) }
        await tap { $0.setSpeed(choiceID: "fast") }
        await tap { $0.setOption(id: "contextWindow", value: .string("1m")) }
        await tap { $0.setRuntime(.auto) }
        await tap { $0.selectModel(id: "claude") }

        let saved = client.recordedComposerConfigurations
        XCTAssertEqual(saved.count, 5)
        XCTAssertEqual(saved[0].effort, .medium)
        XCTAssertEqual(saved[1].optionSelections, [
            ProviderOptionSelection(id: "reasoningEffort", value: .string("medium")),
            ProviderOptionSelection(id: "serviceTier", value: .string("fast")),
        ], "the earlier effort choice travels with the speed choice")
        XCTAssertTrue(saved[2].optionSelections.contains(ProviderOptionSelection(id: "contextWindow", value: .string("1m"))))
        XCTAssertEqual(saved[3].runtimeMode, .auto)
        XCTAssertEqual(saved[4].modelID, "claude")
        XCTAssertEqual(saved[4].runtimeMode, .approvalRequired, "Claude does not offer Auto, so the model change snaps")
        XCTAssertTrue(viewModel.isModelPickerPresented, "Applying a choice does not dismiss the sheet")
        XCTAssertTrue(session.hasUserEdits)
    }

    private func sourcesRoot(filePath: String = #filePath) -> URL {
        URL(fileURLWithPath: filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources")
    }

    private func swiftSources(under root: URL) throws -> [(url: URL, text: String)] {
        let enumerator = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil)
        var files: [URL] = []
        while let url = enumerator?.nextObject() as? URL {
            if url.pathExtension == "swift" { files.append(url) }
        }
        XCTAssertFalse(files.isEmpty)
        return try files.sorted { $0.path < $1.path }.map { url in
            (url, try String(contentsOf: url, encoding: .utf8))
        }
    }
}
