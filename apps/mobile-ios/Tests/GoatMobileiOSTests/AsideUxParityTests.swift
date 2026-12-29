import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Aside UX Parity")
struct AsideUxParityTests {
    private static func asideSources() -> [ComposerProviderModelSource] {
        [
            ComposerProviderModelSource(id: "opencodex", label: "OpenCodex", status: nil, remainingPercent: 82, available: true),
            ComposerProviderModelSource(id: "aside-free", label: "Aside Free", status: nil, remainingPercent: 100, available: true),
            ComposerProviderModelSource(id: "claude", label: "Claude", status: "expired", remainingPercent: nil, available: false),
        ]
    }

    private static func asideModels(sources: [ComposerProviderModelSource] = asideSources()) -> [ComposerModelOption] {
        [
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
                id: "claude/sonnet-4-6",
                displayName: "Claude Sonnet 4.6",
                providerLabel: "Aside",
                providerInstanceID: "aside",
                subtitle: "Claude",
                subProvider: "Claude",
                providerSources: sources,
                providerDriver: "aside"
            ),
        ]
    }

    @Test("Aside shows auth details and setup copy even when canAuthenticate is false")
    func asideShowsAuthDetailsWhenCanAuthenticateFalse() {
        #expect(!SettingsProviderAccountInclusion.signsInHere(driver: "aside", installed: true, canAuthenticate: false))
        #expect(SettingsProviderAccountInclusion.showsAuthDetails(driver: "aside", installed: true, canAuthenticate: false))

        let account = SettingsProviderAccount(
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
            message: "Run `aside login` or set an API token."
        )
        #expect(SettingsProviderAccountInclusion.showsAccount(account))
        #expect(account.message == "Run `aside login` or set an API token.")
    }

    @Test("LiveHostCatalogStore parses probe.providerSources and subProvider onto ComposerModelOption")
    func catalogParsesProviderSources() throws {
        let store = LiveHostCatalogStore()
        let frame: [String: Any] = [
            "type": "providers",
            "providers": [
                [
                    "instanceId": "aside",
                    "driver": "aside",
                    "enabled": true,
                    "probe": [
                        "installed": true,
                        "status": "ready",
                        "auth": ["status": "authenticated"],
                        "providerSources": [
                            ["id": "opencodex", "label": "OpenCodex", "remainingPercent": 82, "available": true],
                            ["id": "aside-free", "label": "Aside Free", "remainingPercent": 100, "available": true],
                            ["id": "claude", "label": "Claude", "status": "expired", "available": false],
                        ],
                        "models": [
                            ["slug": "opencodex/gpt-5.4", "name": "GPT-5.4", "subProvider": "OpenCodex"],
                            ["slug": "aside/normal", "name": "Aside Normal", "subProvider": "Aside Free"],
                        ],
                    ],
                ],
            ],
        ]
        #expect(store.updateProviders(from: frame, environmentID: "env-1"))
        let catalog = try #require(store.liveModelsByEnvironment()["env-1"])
        #expect(catalog.models.count == 2)
        #expect(catalog.models[0].providerSources.map(\.id) == ["opencodex", "aside-free", "claude"])
        #expect(catalog.models[0].subProvider == "OpenCodex")
        #expect(catalog.models[0].providerSources[0].remainingPercent == 82)
        #expect(catalog.models[0].providerSources[2].available == false)
    }

    @Test("ComposerPickerState filters by active providerSource, allows cross-source search, and blocks unavailable sources")
    func pickerStateProviderSourceFilteringAndSearch() {
        let models = Self.asideModels()
        var state = ComposerPickerState(
            models: models,
            config: ComposerConfiguration(modelID: "opencodex/gpt-5.4", modelLabel: "GPT-5.4", providerInstanceID: "aside"),
            stage: .models
        )

        #expect(state.activeProviderSources.count == 3)
        #expect(state.activeProviderSource?.id == "opencodex")
        #expect(state.visibleModels.map(\.id) == ["opencodex/gpt-5.4"])

        // Switch to Aside Free
        state.selectProviderSource(Self.asideSources()[1])
        #expect(state.activeProviderSource?.id == "aside-free")
        #expect(state.visibleModels.map(\.id) == ["aside/normal"])

        // Unavailable source cannot be selected while available sources exist
        state.selectProviderSource(Self.asideSources()[2])
        #expect(state.activeProviderSource?.id == "aside-free")

        // Search finds models across ALL sources under Aside
        state.searchQuery = "gpt"
        #expect(state.visibleModels.map(\.id) == ["opencodex/gpt-5.4"])
        state.searchQuery = "claude"
        #expect(state.visibleModels.map(\.id) == ["claude/sonnet-4-6"])
        #expect(state.isInert(models[2]))

        // Picking an unavailable-source model is refused
        state.selectModel(id: "claude/sonnet-4-6", providerInstanceID: "aside")
        #expect(state.config.modelID == "opencodex/gpt-5.4")

        // Picking an available model remembers its source
        state.searchQuery = ""
        state.selectModel(id: "aside/normal", providerInstanceID: "aside")
        #expect(state.config.modelID == "aside/normal")
        #expect(state.activeProviderSource?.id == "aside-free")
    }

    @Test("New Aside UX strings are localized in Localizable.xcstrings without hardcoded fallbacks")
    func newStringsAreLocalizedInKorean() {
        let ko = Locale(identifier: "ko")
        let setupCopy = GoatL10n.sourceText(
            "Uses your Aside CLI sign-in (aside login) or a Remote Control API token in desktop Settings.",
            locale: ko
        )
        #expect(setupCopy != "Uses your Aside CLI sign-in (aside login) or a Remote Control API token in desktop Settings.")
        #expect(setupCopy.contains("aside login"))

        let sourceAria = ComposerPickerL10n.sourceSwitchAccessibility(provider: "Aside", source: "OpenCodex", ko)
        #expect(sourceAria.contains("Aside"))
        #expect(sourceAria.contains("OpenCodex"))
        #expect(sourceAria != "Aside source: OpenCodex")
    }

    @Test("The remaining percent of a source reads right in all 9 locales", arguments: [
        ("en", "82% left"), ("ko", "82% 남음"), ("ja", "残り82%"), ("zh", "剩余 82%"), ("es", "Queda 82%"),
        ("fr", "82% restants"), ("de", "82% übrig"), ("pt-BR", "82% restantes"), ("ru", "Осталось 82%"),
    ])
    func percentLeftIsLocalized(locale: String, expected: String) {
        #expect(ComposerPickerL10n.percentLeft(82, Locale(identifier: locale)) == expected)
    }

    @Test("LiveProviderAccountsStore parses shareActiveThreadMcp for Aside only")
    func providerAccountsStoreParsesShareActiveThreadMcp() throws {
        let store = LiveProviderAccountsStore()
        let frame: [String: Any] = [
            "type": "providers",
            "providers": [
                [
                    "instanceId": "aside",
                    "driver": "aside",
                    "enabled": true,
                    "shareActiveThreadMcp": true,
                    "probe": ["installed": true, "status": "ready", "auth": ["status": "authenticated"]],
                ],
                [
                    "instanceId": "aside-off",
                    "driver": "aside",
                    "enabled": true,
                    "probe": ["installed": true, "status": "warning", "auth": ["status": "unauthenticated"]],
                ],
                [
                    "instanceId": "codex",
                    "driver": "codex",
                    "enabled": true,
                    "shareActiveThreadMcp": true,
                    "probe": ["installed": true, "status": "ready", "auth": ["status": "authenticated"]],
                ],
            ],
        ]
        store.receive(
            frame,
            environmentID: "env-1",
            socketID: "sock-1",
            label: "Mac Studio",
            scopes: ["orchestration:read"]
        )
        let env = try #require(store.snapshotForTesting("env-1"))
        let aside = try #require(env.providers.first { $0.instanceID == "aside" })
        let asideOff = try #require(env.providers.first { $0.instanceID == "aside-off" })
        let codex = try #require(env.providers.first { $0.instanceID == "codex" })
        #expect(aside.shareActiveThreadMcp == true)
        #expect(asideOff.shareActiveThreadMcp == false)
        #expect(codex.shareActiveThreadMcp == false)
    }

    @Test("Aside setup guidance deduplicates matching probe.message across locales and keeps distinct details")
    func asideProbeMessageDeduplication() {
        let enGuidance = AsideProviderPresentation.setupGuidance(locale: Locale(identifier: "en"))
        let koGuidance = AsideProviderPresentation.setupGuidance(locale: Locale(identifier: "ko"))

        #expect(AsideProviderPresentation.distinctProbeMessage(enGuidance, comparedTo: enGuidance) == nil)
        #expect(AsideProviderPresentation.distinctProbeMessage("  \(enGuidance.uppercased())  ", comparedTo: enGuidance) == nil)
        #expect(AsideProviderPresentation.distinctProbeMessage(enGuidance, comparedTo: koGuidance) == nil)
        #expect(AsideProviderPresentation.distinctProbeMessage(koGuidance, comparedTo: koGuidance) == nil)
        #expect(AsideProviderPresentation.distinctProbeMessage("   ", comparedTo: enGuidance) == nil)
        #expect(
            AsideProviderPresentation.distinctProbeMessage("  Aside CLI not found on PATH.  ", comparedTo: enGuidance)
                == "Aside CLI not found on PATH."
        )
    }

    @Test("ComposerModelStageView resets scroll target to selected row when present, else top row on providerSource change")
    func sourceChangeScrollTargetResetsToTopRow() {
        let models = Self.asideModels()
        var state = ComposerPickerState(
            models: models,
            config: ComposerConfiguration(modelID: "opencodex/gpt-5.4", modelLabel: "GPT-5.4", providerInstanceID: "aside"),
            stage: .models
        )
        let selectedTarget = ComposerModelStageView.sourceChangeScrollTarget(
            rows: state.visibleModels,
            selectedKey: state.selectedModel?.selectionKey
        )
        #expect(selectedTarget?.id == "aside::opencodex/gpt-5.4")
        #expect(selectedTarget?.anchor == .center)

        state.selectProviderSource(Self.asideSources()[1])
        let topTarget = ComposerModelStageView.sourceChangeScrollTarget(
            rows: state.visibleModels,
            selectedKey: state.selectedModel?.selectionKey
        )
        #expect(topTarget?.id == "aside::aside/normal")
        #expect(topTarget?.anchor == .top)
        #expect(ComposerModelStageView.sourceChangeScrollTarget(rows: [], selectedKey: nil) == nil)
    }

    @Test("Aside shareActiveThreadMcp copy is localized across all 9 locales")
    func shareActiveThreadMcpCopyIsLocalizedInAllNineLocales() {
        let en = Locale(identifier: "en")
        let nonEnglish = ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"].map(Locale.init(identifier:))
        let keys: [GoatL10nSourceText] = [
            "Share active GOAT thread",
            "While an Aside turn runs, its goat2 MCP server acts as that GOAT thread. Each turn has its own ID, so other conversations and programs cannot act as the thread.",
            "Change this in GOAT desktop Settings.",
            "On",
            "Off",
        ]
        for key in keys {
            let english = GoatL10n.sourceText(key, locale: en)
            for locale in nonEnglish {
                let localized = GoatL10n.sourceText(key, locale: locale)
                #expect(!localized.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                #expect(localized != english, "Expected \(locale.identifier) translation for \(english)")
            }
        }
    }
}
