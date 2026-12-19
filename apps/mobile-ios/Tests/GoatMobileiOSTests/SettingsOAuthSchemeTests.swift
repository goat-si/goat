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

    /// RN runPost shows the host's own message (useMobileConnectors.ts:358-376), so an older host that refuses the
    /// return scheme explains itself; without a message RN says "Request failed.".
    @Test func aHostRefusalShowsTheHostMessage() async {
        let refused = connectors("goat2-native", registered: ["goat2-native"]) { _ in
            throw GoatCoreError.rpcFailure(message: "mobileScheme is not allowed")
        }
        await refused.perform(.startOAuth(server: "mail", mobileScheme: "goat2-native"))
        #expect(refused.error == "mobileScheme is not allowed")

        let silent = connectors("goat2-native", registered: ["goat2-native"]) { _ in throw GoatCoreError.rpcFailure(message: "") }
        await silent.perform(.startOAuth(server: "mail", mobileScheme: "goat2-native"))
        #expect(silent.error == "Request failed.")
    }

    /// Slack and Discord return through the channels bridge, which accepts goat2-native and goat2-native-dev since its
    /// redeploy from goat2 d5287d171323, so channel sign-in follows only the schemes this build registers.
    @Test func channelSignInFollowsTheRegisteredScheme() {
        func channels(_ scheme: String) -> SettingsBotChannelsModel {
            SettingsBotChannelsModel(load: { .noComputer }, callbackScheme: scheme,
                                     acceptsScheme: { GoatDeepLink.acceptsScheme($0, registered: [scheme]) })
        }
        #expect(channels("goat2").canConnect(.slack))
        #expect(channels("goat2-native").canConnect(.slack))
        #expect(channels("goat2-native-dev").canConnect(.discord))
        #expect(channels("goat2-native-dev").canConnect(.telegram))
        let unregistered = SettingsBotChannelsModel(load: { .noComputer }, callbackScheme: "goat2", acceptsScheme: { _ in false })
        #expect(!unregistered.canConnect(.slack))
        #expect(unregistered.canConnect(.telegram), "Telegram links by code and needs no return URL")
    }
}
