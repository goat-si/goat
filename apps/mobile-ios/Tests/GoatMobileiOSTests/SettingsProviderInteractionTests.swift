import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderInteractionSpy: SettingsProviderAuthServing {
    var starts: [String?] = []
    var responses: [(String, String)] = []
    var calls = 0
    let initial: SettingsProviderAuthState
    init(_ initial: SettingsProviderAuthState) { self.initial = initial }
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let value = initial
        return AsyncThrowingStream { continuation in continuation.yield(value); continuation.finish() }
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        starts.append(methodID); return initial
    }
    func respond(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        responses.append((flowID, interactionID)); return initial
    }
    func logout(environmentID: String, instanceID: String) async throws { calls += 1 }
}

@MainActor
@Suite("Provider sign-in interaction")
struct SettingsProviderInteractionTests {
    @Test func multipleMethodsRequireAChoice() async {
        let state = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil,
            methods: [.init(id: "one", name: "First", canRemove: false), .init(id: "two", name: "Second", canRemove: false)], interaction: nil)
        let client = ProviderInteractionSpy(state)
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client, canManage: { true })
        await model.watch()
        await model.chooseSignIn()
        #expect(model.choosingMethod)
        #expect(client.starts.isEmpty)
        await model.start(methodID: "two")
        #expect(client.starts.count == 1)
        #expect(client.starts.first! == "two")
    }
    @Test func responsesCarryTheCurrentFlowAndInteraction() async {
        let state = SettingsProviderAuthState(instanceID: "p", phase: "waiting", flowID: "flow", authorizationURL: nil, message: nil,
            methods: [], interaction: .terminal(id: "interaction", output: "Enter code"))
        let client = ProviderInteractionSpy(state)
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client, canManage: { true })
        await model.watch()
        #expect(await model.respond(.terminal("answer\r")))
        #expect(client.responses.map { $0.0 } == ["flow"])
        #expect(client.responses.map { $0.1 } == ["interaction"])
    }
    @Test func previewRejectsAResponseForAnOldInteraction() async throws {
        let client = PreviewGoatCoreClient()
        let state = try await client.startProviderAuth(environmentID: "studio", instanceID: "codex", methodID: nil)
        let flowID = try #require(state.flowID)
        await #expect(throws: GoatCoreError.self) {
            try await client.respondProviderAuth(environmentID: "studio", instanceID: "codex", flowID: flowID,
                                                 interactionID: "stale", response: .credentials([:]))
        }
    }

    @Test func externalURLsRejectCredentialsAndControlCharacters() {
        #expect(SettingsProviderSignInURL.parse("https://user:pass@example.test/") == nil)
        #expect(SettingsProviderSignInURL.parse("https://example.test/\npath") == nil)
        #expect(SettingsProviderSignInURL.parse(" https://example.test/") == nil)
    }

    @Test func signInStatePreservesTheOriginalURLForValidation() {
        let raw = "https://example.test/\npath"
        let state = SettingsProviderAuthState(instanceID: "p", phase: "waiting", flowID: "flow", authorizationURL: raw,
                                              message: nil, methods: [], interaction: nil)
        #expect(state.authorizationURL == raw)
        #expect(state.authorizationURL.flatMap(SettingsProviderSignInURL.parse) == nil)
    }

}
