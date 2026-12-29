import Foundation
import Testing
@testable import GoatMobileiOSCore

/// P12U-02: OAuth return schemes follow the build's own registered schemes (GoatDeepLink.acceptsScheme). Hosts with
/// goat2 #6717 accept goat2-native and goat2-native-dev for connector sign-in, and the channels bridge accepts them
/// since its redeploy from goat2 d5287d171323.
@MainActor
@Suite("Settings OAuth return schemes")
struct SettingsOAuthSchemeTests {
    private func connectors(_ scheme: String, registered: Set<String>,
                            perform: @escaping @MainActor (SettingsConnectorAction) async throws -> URL? = { _ in nil }) -> SettingsBotConnectorsModel {
        SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, callbackScheme: scheme,
                                   perform: perform, acceptsScheme: { GoatDeepLink.acceptsScheme($0, registered: registered) })
    }

    @Test func connectorSignInFollowsTheRegisteredScheme() {
        #expect(connectors("goat2-native", registered: ["goat2-native"]).canStartOAuth)
        #expect(connectors("goat2-native-dev", registered: ["goat2-native-dev"]).canStartOAuth)
        #expect(!connectors("goat2-dev", registered: ["goat2-native-dev"]).canStartOAuth, "a scheme this build does not register")
    }

    @Test func connectorReturnAcceptsTheNativeScheme() async {
        var opened: [URL] = []
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in },
            callbackScheme: "goat2-native-dev",
            perform: { _ in URL(string: "https://accounts.example.invalid/authorize?state=fixture")! },
            openURL: { opened.append($0) }, acceptsScheme: { GoatDeepLink.acceptsScheme($0, registered: ["goat2-native-dev"]) })
        await model.perform(.startOAuth(server: "mail", mobileScheme: "goat2-native-dev"))
        #expect(opened.count == 1)
        await model.handleOAuthReturn(URL(string: "goat2-native-dev://oauth/connector-callback?state=fixture&result=error")!)
        #expect(model.error == "OAuth sign-in did not complete. Try again or use manual fallback.")
    }
}
