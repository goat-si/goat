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
}
