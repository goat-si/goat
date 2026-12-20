import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class DraftRaceSource: SettingsProviderAuthServing {
    private var stream: AsyncThrowingStream<SettingsProviderAuthState, any Error>.Continuation?
    private var commandWaiter: CheckedContinuation<Void, Never>?
    private var commandStarted = false
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    func state(_ id: String) -> SettingsProviderAuthState {
        .init(instanceID: "p", phase: "waiting", flowID: "flow", authorizationURL: nil, message: nil, methods: [], interaction: .terminal(id: id, output: ""))
    }
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let (result, continuation) = AsyncThrowingStream<SettingsProviderAuthState, any Error>.makeStream()
        stream = continuation; continuation.yield(state("old")); return result
    }
    func respond(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        commandStarted = true; commandWaiter?.resume(); commandWaiter = nil
        await withCheckedContinuation { releaseWaiter = $0 }
        return state("old")
    }
    func waitForCommand() async { if !commandStarted { await withCheckedContinuation { commandWaiter = $0 } } }
    func advance() { stream?.yield(state("new")) }
    func release() { releaseWaiter?.resume(); releaseWaiter = nil }
    func logout(environmentID: String, instanceID: String) async throws {}
}

@MainActor
@Suite("Provider authentication draft race")
struct SettingsProviderDraftRaceTests {
    @Test func olderResponsePreservesNewInteractionDraft() async throws {
        let source = DraftRaceSource()
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: source, canManage: { true })
        let watch = Task { await model.watch() }
        let clock = ContinuousClock(); let deadline = clock.now.advanced(by: .seconds(2))
        // discipline-allow: test-fixed-sleep bounded polling for an async stream snapshot; no child process
        while model.state == nil && clock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        guard model.state != nil else { watch.cancel(); await watch.value; Issue.record("Auth state did not arrive"); return }
        model.values["input"] = "old"
        let response = Task { await model.respond(.terminal("old")) }
        await source.waitForCommand(); source.advance()
        let nextDeadline = clock.now.advanced(by: .seconds(2))
        // discipline-allow: test-fixed-sleep bounded polling for an async stream snapshot; no child process
        while model.state?.interaction?.id != "new" && clock.now < nextDeadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(model.state?.interaction?.id == "new")
        model.values["input"] = "new draft"
        source.release(); _ = await response.value
        #expect(model.values["input"] == "new draft")
        watch.cancel(); await watch.value
    }
    @Test func inputsAreDisabledWhilePending() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let view = try String(contentsOf: root.appendingPathComponent("Sources/Features/SettingsSuite/ProviderAccounts/SettingsProviderAccountAuthView.swift"), encoding: .utf8)
        let disabledInputs = view.contains(".providerUncorrectedInput().disabled(disabled)")
        #expect(disabledInputs)
    }
}
