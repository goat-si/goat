import XCTest
@testable import GoatMobileiOSCore

/// Each native build takes the links of the scheme it registers (`CFBundleURLTypes`, from `GOAT_URL_SCHEME` in
/// `Configs/*.xcconfig`): Preview `goat2-native`, Dev `goat2-native-dev`, production cutover `goat2`. The Preview and
/// Dev schemes differ from RN's (`goat2`, `goat2-dev`, `goat2-preview`, `mobileAppIdentity.ts:20-41`) so the native
/// app installs beside the RN app without two apps claiming one scheme.
@MainActor
final class S1LinkSchemeTests: XCTestCase {
    /// The Info.plist `CFBundleURLTypes` a build carries.
    private func info(_ schemes: String...) -> [String: Any] {
        ["CFBundleURLTypes": [["CFBundleURLName": "si.goat.test", "CFBundleURLSchemes": schemes]]]
    }

    func testTheSchemesComeFromTheBundlesURLTypes() {
        XCTAssertEqual(GoatDeepLink.registeredSchemes(infoDictionary: info("goat2-native")), ["goat2-native"])
        XCTAssertEqual(GoatDeepLink.registeredSchemes(infoDictionary: info("goat2-native-dev")), ["goat2-native-dev"])
        XCTAssertEqual(GoatDeepLink.registeredSchemes(infoDictionary: info("goat2")), ["goat2"])
        XCTAssertEqual(GoatDeepLink.registeredSchemes(infoDictionary: info("GOAT2-Native-Dev")), ["goat2-native-dev"],
                       "URL schemes are case-insensitive")
        XCTAssertEqual(GoatDeepLink.registeredSchemes(infoDictionary: [:]), [], "A bundle without URL types takes no links")
        XCTAssertEqual(GoatDeepLink.registeredSchemes(infoDictionary: nil), [])
    }

    /// The accessor other surfaces (Settings OAuth return URLs) call, so they take the same schemes as app links.
    func testAcceptsSchemeChecksTheBuildsRegisteredSchemes() {
        let dev = GoatDeepLink.registeredSchemes(infoDictionary: info("goat2-native-dev"))
        XCTAssertTrue(GoatDeepLink.acceptsScheme("goat2-native-dev", registered: dev))
        XCTAssertTrue(GoatDeepLink.acceptsScheme("GOAT2-Native-Dev", registered: dev))
        XCTAssertFalse(GoatDeepLink.acceptsScheme("goat2-dev", registered: dev))
        XCTAssertFalse(GoatDeepLink.acceptsScheme("goat2", registered: dev))
        let production = GoatDeepLink.registeredSchemes(infoDictionary: info("goat2"))
        XCTAssertTrue(GoatDeepLink.acceptsScheme("goat2", registered: production))
        XCTAssertEqual(GoatDeepLink.acceptsScheme("goat2"), GoatDeepLink.appSchemes.contains("goat2"),
                       "Without a set it checks the running build's schemes")
    }

    private func navigator(registering scheme: String) -> GoatNavigator {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        navigator.linkSchemes = GoatDeepLink.registeredSchemes(infoDictionary: info(scheme))
        return navigator
    }

    func testEachBuildOpensItsOwnSchemesLinksOnly() throws {
        let dev = navigator(registering: "goat2-native-dev")
        XCTAssertTrue(dev.open(url: try XCTUnwrap(URL(string: "goat2-native-dev://inbox"))))
        XCTAssertEqual(dev.selectedTab, .inbox)
        for other in ["goat2://library", "goat2-dev://library", "goat2-preview://library", "goat2-native://library"] {
            XCTAssertFalse(dev.open(url: try XCTUnwrap(URL(string: other))), "The Dev build does not register \(other)")
        }
        XCTAssertEqual(dev.selectedTab, .inbox)

        let preview = navigator(registering: "goat2-native")
        XCTAssertTrue(preview.open(url: try XCTUnwrap(URL(string: "goat2-native://library"))))
        XCTAssertEqual(preview.selectedTab, .library)
        XCTAssertFalse(preview.open(url: try XCTUnwrap(URL(string: "goat2-native-dev://inbox"))))

        let production = navigator(registering: "goat2")
        XCTAssertTrue(production.open(url: try XCTUnwrap(URL(string: "goat2://inbox"))), "Production keeps the shipping scheme")
        XCTAssertEqual(production.selectedTab, .inbox)
        XCTAssertFalse(production.open(url: try XCTUnwrap(URL(string: "goat2-native://library"))))
    }
}
