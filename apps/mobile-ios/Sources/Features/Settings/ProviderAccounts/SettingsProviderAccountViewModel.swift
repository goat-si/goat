import Foundation
import Observation

@MainActor
protocol SettingsProviderAuthServing {
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error>
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState
    func respond(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState
    func complete(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState
    func cancel(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState
    func logout(environmentID: String, instanceID: String) async throws
    func removeMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState
}

/// A test can implement just the operations it observes; missing operations fail honestly.
extension SettingsProviderAuthServing {
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> { throw GoatCoreError.coreBindingNotAttached(operation: "subscribeProviderAuth") }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState { throw GoatCoreError.coreBindingNotAttached(operation: "startProviderAuth") }
    func respond(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState { throw GoatCoreError.coreBindingNotAttached(operation: "respondProviderAuth") }
    func complete(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState { throw GoatCoreError.coreBindingNotAttached(operation: "completeProviderAuth") }
    func cancel(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState { throw GoatCoreError.coreBindingNotAttached(operation: "cancelProviderAuth") }
    func removeMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState { throw GoatCoreError.coreBindingNotAttached(operation: "removeProviderAuthMethod") }
}

/// Sign-in and sign-out interaction (apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:225-533, origin/goat2).
@Observable
@MainActor
final class SettingsProviderAccountViewModel {
    let environmentID: String
    let instanceID: String
    private(set) var signOutConfirmationPresented = false
    private(set) var choosingMethod = false
    private(set) var errorMessage: String?
    private(set) var authError: String?
    private(set) var pending = false
    private var operationGeneration: UInt = 0
    private var streamRevision: UInt = 0
    private(set) var state: SettingsProviderAuthState?
    private var permissionOverride: Bool?
    private var removePermissionOverride: Bool?
    private var openedSignIn = false
    var values: [String: String] = [:]
    @ObservationIgnored private let auth: any SettingsProviderAuthServing
    @ObservationIgnored private let canManage: @MainActor () -> Bool
    @ObservationIgnored private let canRemoveMethod: @MainActor () -> Bool
    @ObservationIgnored private let onChange: @MainActor () async -> Void
    init(environmentID: String, instanceID: String, auth: any SettingsProviderAuthServing,
         canManage: @escaping @MainActor () -> Bool, canRemoveMethod: @escaping @MainActor () -> Bool = { false },
         onChange: @escaping @MainActor () async -> Void = {}) {
        self.environmentID = environmentID; self.instanceID = instanceID; self.auth = auth; self.canManage = canManage; self.canRemoveMethod = canRemoveMethod; self.onChange = onChange
    }
    func updatePermission(_ allowed: Bool, canRemove: Bool) { permissionOverride = allowed; removePermissionOverride = canRemove }
    private var permitted: Bool { permissionOverride ?? canManage() }
    var active: Bool { SettingsProviderAuthPresentation.isActive(state?.phase) }
    func signedIn(status: String) -> Bool {
        SettingsProviderAuthPresentation.isSignedIn(status: status, phase: state?.phase)
    }
    func watch() async {
        do {
            let stream = try await auth.watch(environmentID: environmentID, instanceID: instanceID)
            for try await next in stream {
                let becameSignedIn = next.phase == "succeeded" && state?.phase != "succeeded"
                try update(next)
                streamRevision &+= 1
                if becameSignedIn {
                    let refresh = onChange
                    Task { await refresh() }
                }
            }
        } catch {
            guard !Task.isCancelled, !(error is CancellationError) else { return }
            authError = SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not check provider sign-in."))
        }
    }
    private func update(_ next: SettingsProviderAuthState) throws {
        guard next.instanceID == instanceID else {
            streamRevision &+= 1; state = nil; values = [:]
            throw GoatCoreError.rpcFailure(message: "Provider sign-in response did not match this account.")
        }
        if state?.flowID != next.flowID || state?.interaction?.id != next.interaction?.id { values = [:] }
        authError = nil
        state = next
    }
    private func run(_ operation: () async throws -> SettingsProviderAuthState) async -> Bool {
        guard !pending, permitted else { return false }
        operationGeneration &+= 1
        let generation = operationGeneration
        pending = true; errorMessage = nil
        defer { if operationGeneration == generation { pending = false } }
        do {
            let revision = streamRevision
            let next = try await operation()
            guard next.instanceID == instanceID else {
                state = nil; values = [:]
                throw GoatCoreError.rpcFailure(message: "Provider sign-in response did not match this account.")
            }
            if revision == streamRevision { try update(next) }
            if revision == streamRevision && next.phase == "succeeded" {
                if operationGeneration == generation { pending = false }
                await onChange()
            }
            return true
        } catch {
            guard !Task.isCancelled, !(error is CancellationError) else { return false }
            errorMessage = SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not update provider sign-in.")); return false
        }
    }
    func chooseSignIn() async {
        guard !pending, permitted, state != nil else { return }
        if (state?.methods?.count ?? 0) > 1 { choosingMethod = true; return }
        await start(methodID: nil)
    }
    func cancelChoosingMethod() { choosingMethod = false }
    /// Opens the sign-in of an account that was just added, once. The model owns the task: the view's trigger changes as soon
    /// as the sign-in begins, and a task tied to it would cancel its own request.
    @discardableResult
    func openSignInOnce(status: String, onFinished: @escaping @MainActor () -> Void = {}) -> Task<Void, Never>? {
        guard !openedSignIn else { return nil }
        openedSignIn = true
        return Task {
            // A Claude folder can bring its own sign-in, and a flow can already be open.
            if !signedIn(status: status) && !active { await chooseSignIn() }
            onFinished()
        }
    }
    func reportError(_ message: String) { errorMessage = message }
    func start(methodID: String?) async {
        choosingMethod = false
        _ = await run { try await auth.start(environmentID: environmentID, instanceID: instanceID, methodID: methodID) }
    }
    func respond(_ response: SettingsProviderAuthResponse) async -> Bool {
        guard let flowID = state?.flowID, let interactionID = state?.interaction?.id else { return false }
        let submittedValues = values
        let succeeded = await run { try await auth.respond(environmentID: environmentID, instanceID: instanceID,
                                                           flowID: flowID, interactionID: interactionID, response: response) }
        if succeeded && state?.flowID == flowID && state?.interaction?.id == interactionID && values == submittedValues { values = [:] }
        return succeeded
    }
    func complete(callback: String) async {
        guard let flowID = state?.flowID, !callback.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        let interactionID = state?.interaction?.id
        let submittedValues = values
        let succeeded = await run { try await auth.complete(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: callback) }
        if succeeded && state?.flowID == flowID && state?.interaction?.id == interactionID && values == submittedValues { values = [:] }
    }
    func cancelSignIn() async {
        guard let flowID = state?.flowID else { return }
        _ = await run { try await auth.cancel(environmentID: environmentID, instanceID: instanceID, flowID: flowID) }
    }
    func removeMethod(_ methodID: String) async {
        guard !active, (removePermissionOverride ?? canRemoveMethod()), state?.methods?.contains(where: { $0.id == methodID && $0.canRemove }) == true else { return }
        _ = await run { try await auth.removeMethod(environmentID: environmentID, instanceID: instanceID, methodID: methodID) }
    }
    func requestSignOut() {
        guard !pending, permitted else { return }
        signOutConfirmationPresented = true
    }
    func cancelSignOut() { signOutConfirmationPresented = false }
    func confirmSignOut() async {
        guard signOutConfirmationPresented, !pending, permitted else { return }
        signOutConfirmationPresented = false
        operationGeneration &+= 1
        let generation = operationGeneration
        pending = true; errorMessage = nil
        defer { if operationGeneration == generation { pending = false } }
        do {
            try await auth.logout(environmentID: environmentID, instanceID: instanceID)
            if operationGeneration == generation { pending = false }
            await onChange()
        }
        catch {
            guard !Task.isCancelled, !(error is CancellationError) else { return }
            errorMessage = SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not update provider sign-in."))
        }
    }
}
