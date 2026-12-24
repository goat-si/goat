import Foundation
import Observation

@MainActor
@Observable
final class SecretProvidersViewModel {
    enum Phase: Equatable { case loading, ready, unavailable(SecretProvidersProblem) }

    /// A removal that waits for a yes, because these places still read from the account.
    struct PendingRemoval: Equatable, Identifiable {
        let account: OnePasswordAccount
        let uses: [OnePasswordUse]
        var id: String { account.id }
    }

    private(set) var phase = Phase.loading
    private(set) var accounts: [OnePasswordAccount] = []
    private(set) var uses: [String: [OnePasswordUse]] = [:]
    private(set) var tests: [String: OnePasswordTestResult] = [:]
    private(set) var testingID: String?
    private(set) var isSaving = false
    /// What went wrong with the last change. The list itself stays.
    private(set) var problem: SecretProvidersProblem?
    var pendingRemoval: PendingRemoval?

    let machine: String
    @ObservationIgnored private var revision = ""
    @ObservationIgnored private let call: (SecretProvidersCall) async throws -> SecretProvidersReply

    init(machine: String, call: @escaping (SecretProvidersCall) async throws -> SecretProvidersReply) {
        self.machine = machine
        self.call = call
    }

    func load() async {
        if accounts.isEmpty { phase = .loading }
        do {
            apply(try await call(.list))
            problem = nil
            phase = .ready
        } catch {
            phase = .unavailable(SecretProvidersProblem(error))
        }
    }

    /// True when the account is stored. After a conflict the new list is shown and the person decides again.
    func save(_ account: OnePasswordAccount) async -> Bool {
        guard !isSaving else { return false }
        isSaving = true
        defer { isSaving = false }
        do {
            apply(try await call(.set(account, revision: revision)))
            problem = nil
            tests[account.id] = nil
            return true
        } catch {
            await fail(error)
            return false
        }
    }

    /// Asks the machine first. One that still reads from the account answers with the places, and nothing is removed.
    func remove(_ account: OnePasswordAccount, inUseConfirmed: Bool = false) async -> Bool {
        guard !isSaving else { return false }
        isSaving = true
        defer { isSaving = false }
        pendingRemoval = nil
        do {
            let reply = try await call(.remove(id: account.id, revision: revision, inUseConfirmed: inUseConfirmed))
            apply(reply)
            problem = nil
            guard accounts.contains(where: { $0.id == account.id }) else { return true }
            let places = reply.uses ?? []
            if places.isEmpty || inUseConfirmed { problem = .failed } else { pendingRemoval = PendingRemoval(account: account, uses: places) }
            return false
        } catch {
            await fail(error)
            return false
        }
    }

    func test(_ account: OnePasswordAccount) async {
        guard testingID == nil else { return }
        testingID = account.id
        defer { testingID = nil }
        tests[account.id] = nil
        do {
            let reply = try await call(.test(id: account.id))
            apply(reply)
            tests[account.id] = reply.test ?? .failed
        } catch {
            await fail(error)
        }
    }

    func loadUses(of account: OnePasswordAccount) async {
        guard let reply = try? await call(.whereUsed(id: account.id)) else { return }
        uses[account.id] = reply.uses ?? []
    }

    func clearProblem() { problem = nil }

    private func apply(_ reply: SecretProvidersReply) {
        revision = reply.revision
        accounts = reply.accounts
    }

    private func fail(_ error: any Error) async {
        let next = SecretProvidersProblem(error)
        if next == .changed, let reply = try? await call(.list) { apply(reply) }
        problem = next
    }
}
