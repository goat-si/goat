import Foundation
import Observation

/// Why a send stopped, or what the person should know before the next tap.
enum SecretFlowNotice: Sendable, Equatable {
    case routeChanged
    case routeLocked
    case answeredElsewhere
    /// The answer may or may not have arrived. The form is kept.
    case sendFailed
    case saveRefused
    case saveUncertain
}

/// The host calls of one request, bound to its thread and request when the sheet opens.
@MainActor
struct SecretRequestActions {
    var checkRoute: () async -> SecretRouteState
    var answer: (InboxSecretSubmission) async throws -> Void
    var answerChoice: (VaultChoiceItem) async throws -> Void
    var create: (_ name: String, _ marker: String, _ value: SecretBytes) async -> VaultSaveResult
    var find: (_ marker: String) async throws -> (id: String, name: String)?
    /// The request still waits for an answer, and the screen still shows its thread.
    var isStillOpen: () -> Bool
}

/// Sends one answer. The route the person saw is pinned at the tap and checked again right before anything leaves the phone.
@MainActor
@Observable
final class SecretRequestFlow {
    enum SaveState: Equatable {
        case idle
        case saved(name: String)
        /// Final for creating: the first save may still finish, so it is never sent a second time.
        case uncertain(marker: String)
    }

    private(set) var isSending = false
    private(set) var saveState: SaveState = .idle
    var notice: SecretFlowNotice?
    @ObservationIgnored private let actions: SecretRequestActions
    @ObservationIgnored private var isClosed = false

    init(actions: SecretRequestActions) { self.actions = actions }

    /// The sheet is gone. A call in flight may finish, but nothing follows it.
    func close() { isClosed = true }

    func send(_ submission: InboxSecretSubmission, saveAs name: String?, seen route: SecretRouteState) async -> Bool {
        await run(seen: route) {
            if let name, route.allowsPhoneVaultSave, let value = submission.value {
                guard await self.save(name: name, value: value) else { return false }
            }
            return await self.deliver { try await self.actions.answer(submission) }
        }
    }

    func send(_ choice: VaultChoiceItem, seen route: SecretRouteState) async -> Bool {
        await run(seen: route) { await self.deliver { try await self.actions.answerChoice(choice) } }
    }

    /// Declining sends no secret, so a locked route does not stop it.
    func decline() async -> Bool {
        guard !isSending else { return false }
        isSending = true
        defer { isSending = false }
        return await deliver { try await self.actions.answer(InboxSecretSubmission(declined: true)) }
    }

    private func run(seen route: SecretRouteState, _ work: () async -> Bool) async -> Bool {
        guard !isSending else { return false }
        guard !route.locksInput else {
            notice = .routeLocked
            return false
        }
        isSending = true
        notice = nil
        defer { isSending = false }
        let current = await actions.checkRoute()
        guard mayContinue() else { return false }
        guard current == route else {
            notice = .routeChanged
            return false
        }
        return await work()
    }

    private func mayContinue() -> Bool {
        guard !isClosed, !Task.isCancelled else { return false }
        guard actions.isStillOpen() else {
            notice = .answeredElsewhere
            return false
        }
        return true
    }

    private func deliver(_ send: () async throws -> Void) async -> Bool {
        guard mayContinue() else { return false }
        do {
            try await send()
            return true
        } catch {
            notice = actions.isStillOpen() && !Self.isClosedRequest(error) ? .sendFailed : .answeredElsewhere
            return false
        }
    }

    private static func isClosedRequest(_ error: any Error) -> Bool {
        let reason = (error as? LiveStructuredRPCError)?.reason ?? ""
        return ["already_answered", "not_found", "request_not_found", "agent_stopped"].contains(reason)
    }

    /// True when the answer may follow: the value is in the vault.
    private func save(name: String, value: String) async -> Bool {
        switch saveState {
        case .saved: return true
        case .uncertain(let marker): return await confirmSave(marker: marker)
        case .idle: break
        }
        let marker = "GOAT iPhone \(UUID().uuidString.lowercased())"
        let bytes = SecretBytes(value)
        for attempt in 1...4 {
            guard mayContinue() else { return false }
            switch await actions.create(attempt == 1 ? name : "\(name)_\(attempt)", marker, bytes) {
            case .saved(_, let savedName):
                saveState = .saved(name: savedName)
                return mayContinue()
            case .nameTaken:
                continue
            case .refused:
                notice = .saveRefused
                return false
            case .uncertain:
                saveState = .uncertain(marker: marker)
                notice = .saveUncertain
                return false
            }
        }
        notice = .saveRefused
        return false
    }

    private func confirmSave(marker: String) async -> Bool {
        guard let found = try? await actions.find(marker) else {
            notice = .saveUncertain
            return false
        }
        saveState = .saved(name: found.name)
        return mayContinue()
    }
}
