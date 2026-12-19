import Testing
@testable import GoatMobileiOSCore

@Suite("Settings connector brands")
struct SettingsConnectorBrandTests {
    @Test func resolvesPresetBeforeConnectorAndFallsBack() {
        #expect(SettingsConnectorBrand.resolve(id: "unknown", preset: "gmail-work") == .gmail)
        #expect(SettingsConnectorBrand.resolve(id: "google-calendar-personal", preset: nil) == .calendar)
        #expect(SettingsConnectorBrand.resolve(id: "unknown", preset: nil) == .generic)
    }
}

extension SettingsConnectorBrandTests {
    @Test func connectorRetainsCatalogPresetForBrandLookup() {
        let connector = SettingsBotConnector(id: "custom", displayName: "Mail", enabled: true, onboardingState: "connected", health: "ok", catalogPresetID: "gmail")
        #expect(SettingsConnectorBrand.resolve(id: connector.id, preset: connector.catalogPresetID) == .gmail)
    }
}

extension SettingsConnectorBrandTests {
    @Test func brandPathsParseWithoutErrors() {
        for brand in SettingsConnectorBrand.allCases {
            #expect(GoatSVGPathParser.parse(brand.path).issues.isEmpty)
        }
    }
}
