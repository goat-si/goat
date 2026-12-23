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
    /// The vault holds an earlier value of this form, and the form changed since.
    case savedEarlierValue(name: String)
}

struct SecretRouteCheck {
    let state: SecretRouteState
    var pin: SecretRoutePin?
}

/// The host calls of one request, bound to its thread and request when the sheet opens. A call with a pin goes over the
/// connection that was checked, or fails before anything is sent.
@MainActor
struct SecretRequestActions {
    var checkRoute: () async -> SecretRouteCheck
    var answer: (InboxSecretSubmission, SecretRoutePin?) async throws -> Void
    var answerChoice: (VaultChoiceItem, SecretRoutePin?) async throws -> Void
    var create: (_ name: String, _ marker: String, _ value: SecretBytes, _ pin: SecretRoutePin?) async -> VaultSaveResult
    var find: (_ marker: String, _ pin: SecretRoutePin?) async throws -> (id: String, name: String)?
    /// The request still waits for an answer, and the screen still shows its thread.
    var isStillOpen: () -> Bool
}

/// The vault save of each request. It outlives the sheet, so closing and opening it again cannot save twice.
@MainActor
@Observable
final class SecretSaveLedger {
    static let shared = SecretSaveLedger()
    private var states: [String: SecretRequestFlow.SaveState] = [:]
    @ObservationIgnored private var values: [String: SecretFingerprint] = [:]

    subscript(key: String) -> SecretRequestFlow.SaveState {
        get { states[key] ?? .idle }
        set {
            states[key] = newValue == .idle ? nil : newValue
            if newValue == .idle { values[key] = nil }
        }
    }

    /// Remembers which value went to the vault, so a corrected one is not taken for saved.
    func began(_ key: String, with value: SecretBytes) { values[key] = SecretFingerprint(value) }
    func isSaved(_ value: SecretBytes, for key: String) -> Bool { values[key] == SecretFingerprint(value) }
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
    /// The answer went out from here, so the request's end needs no explanation.
    private(set) var isAnswered = false
    var notice: SecretFlowNotice?
    @ObservationIgnored private let actions: SecretRequestActions
    @ObservationIgnored private let key: String
    @ObservationIgnored private let ledger: SecretSaveLedger
    @ObservationIgnored private var isClosed = false

    private(set) var saveState: SaveState {
        get { ledger[key] }
        set { ledger[key] = newValue }
    }

    init(actions: SecretRequestActions, key: String, ledger: SecretSaveLedger) {
        self.actions = actions
        self.key = key
        self.ledger = ledger
    }

    /// The sheet is gone. A call in flight may finish, but nothing follows it.
    func close() { isClosed = true }

    func send(_ submission: InboxSecretSubmission, saveAs name: String?, seen route: SecretRouteState) async -> Bool {
        await run(seen: route) { pin in
            if let name, route.allowsPhoneVaultSave, let value = submission.value {
                guard await self.save(name: name, value: value, pin: pin) else { return false }
            }
            return await self.deliver { try await self.actions.answer(submission, pin) }
        }
    }

    func send(_ choice: VaultChoiceItem, seen route: SecretRouteState) async -> Bool {
        await run(seen: route) { pin in await self.deliver { try await self.actions.answerChoice(choice, pin) } }
    }

    /// Declining sends no secret, so a locked route does not stop it.
    func decline() async -> Bool {
        guard !isSending else { return false }
        isSending = true
        defer { isSending = false }
        return await deliver { try await self.actions.answer(InboxSecretSubmission(declined: true), nil) }
    }

    private func run(seen route: SecretRouteState, _ work: (SecretRoutePin?) async -> Bool) async -> Bool {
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
        guard current.state == route else {
            notice = .routeChanged
            return false
        }
        return await work(current.pin)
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
            isAnswered = true
            saveState = .idle
            return true
        } catch is SecretRouteMoved {
            notice = .routeChanged
            return false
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
    private func save(name: String, value: String, pin: SecretRoutePin?) async -> Bool {
        let bytes = SecretBytes(value)
        switch saveState {
        case .saved(let savedName): return isSaved(bytes, as: savedName)
        case .uncertain(let marker): return await confirmSave(marker: marker, value: bytes, pin: pin)
        case .idle: break
        }
        let marker = "GOAT iPhone \(UUID().uuidString.lowercased())"
        for attempt in 1...4 {
            guard mayContinue() else { return false }
            // Unclear until the host says otherwise, also for a sheet that is opened again meanwhile.
            saveState = .uncertain(marker: marker)
            ledger.began(key, with: bytes)
            switch await actions.create(attempt == 1 ? name : "\(name)_\(attempt)", marker, bytes, pin) {
            case .saved(_, let savedName):
                saveState = .saved(name: savedName)
                return mayContinue()
            case .nameTaken:
                saveState = .idle
                continue
            case .refused:
                saveState = .idle
                notice = .saveRefused
                return false
            case .routeMoved:
                saveState = .idle
                notice = .routeChanged
                return false
            case .uncertain:
                notice = .saveUncertain
                return false
            }
        }
        notice = .saveRefused
        return false
    }

    private func isSaved(_ value: SecretBytes, as name: String) -> Bool {
        guard !ledger.isSaved(value, for: key) else { return true }
        notice = .savedEarlierValue(name: name)
        return false
    }

    private func confirmSave(marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> Bool {
        guard let found = try? await actions.find(marker, pin) else {
            notice = .saveUncertain
            return false
        }
        saveState = .saved(name: found.name)
        return mayContinue() && isSaved(value, as: found.name)
    }
}
