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
    /// The Face ID or passcode prompt was closed. Nothing was sent.
    case approvalCancelled
    case ownerNotConfirmed
    case notSealed
    /// A saved item or an op:// reference cannot go through a hub. Nothing was sent.
    case referenceRefused
    /// A sealed answer went out without a clear reply. It is never sent again.
    case sealedUnclear
    /// The picked card is not offered any more, or not as the person saw it.
    case cardGone
}

struct SecretRouteCheck {
    let state: SecretRouteState
    var pin: SecretRoutePin?
    var ticket: SealedAnswerTicket?
    var cards = SavedCards()
    /// A newer check has begun, and what it finds may be stricter.
    var isOutdated = false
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
    /// Sends one envelope. The last argument runs right before it leaves the phone.
    var answerSealed: (InboxSecretSubmission, SealedAnswerTicket, SecretRoutePin, @escaping @MainActor @Sendable () -> Void) async throws -> Void
        = { _, _, _, _ in throw SealedAnswerError.notSealed }
    /// Asks for Face ID, Touch ID or the passcode, and names the card, the site and the machine.
    var confirmCard: (VaultChoiceItem) async -> BiometricAuthorizationOutcome = { _ in .unavailable("") }
    /// Sends the picked card with the typed security code.
    var answerCard: (VaultChoiceItem, String, SecretRoutePin) async throws -> Void
        = { _, _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "secret vault") }
}

/// The vault save and the answers of each request. It outlives the sheet, so closing and opening it again cannot save twice,
/// and an answer that is still on its way is not forgotten.
@MainActor
@Observable
final class SecretSaveLedger {
    static let shared = SecretSaveLedger()
    private var states: [String: SecretRequestFlow.SaveState] = [:]
    @ObservationIgnored private var values: [String: SecretFingerprint] = [:]
    /// Requests whose one sealed answer left this phone.
    @ObservationIgnored private var sealedSent: Set<String> = []
    /// How many answers of a request are on their way, and the requests that got one from here.
    @ObservationIgnored private var answersUnderWay: [String: Int] = [:]
    @ObservationIgnored private var answered: Set<String> = []
    @ObservationIgnored private var endReports: [String: () -> Void] = [:]

    func wasSealedSent(_ key: String) -> Bool { sealedSent.contains(key) }
    func setSealedSent(_ isSent: Bool, for key: String) { if isSent { sealedSent.insert(key) } else { sealedSent.remove(key) } }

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

    func beganAnswer(_ key: String) { answersUnderWay[key, default: 0] += 1 }

    func endedAnswer(_ key: String, wentThrough: Bool) {
        if wentThrough { answered.insert(key) }
        let left = (answersUnderWay[key] ?? 1) - 1
        answersUnderWay[key] = left > 0 ? left : nil
        guard left <= 0, let report = endReports.removeValue(forKey: key), !answered.contains(key) else { return }
        report()
    }

    /// The request is closed. `report` runs unless an answer from here closed it. The thread shows the request closed before
    /// that answer returns, so while one is on its way its outcome decides.
    func requestEnded(_ key: String, elsewhere report: @escaping () -> Void) {
        guard !answered.contains(key) else { return }
        if answersUnderWay[key] == nil { report() } else { endReports[key] = report }
    }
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
    @ObservationIgnored private var isAnswered = false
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
        if route.isSealed { return await sendSealed(submission, seen: route) }
        return await run(seen: route) { check in
            let pin = check.pin
            if let name, route.allowsPhoneVaultSave, let value = submission.value {
                guard await self.save(name: name, value: value, pin: pin) else { return false }
            }
            return await self.deliver { try await self.actions.answer(submission, pin) }
        }
    }

    func send(_ choice: VaultChoiceItem, seen route: SecretRouteState) async -> Bool {
        // A machine refuses a reference that came through another one, and only after the request is used up.
        guard !route.isSealed else {
            notice = .referenceRefused
            return false
        }
        return await run(seen: route) { check in await self.deliver { try await self.actions.answerChoice(choice, check.pin) } }
    }

    /// The question can stay open for long, so everything is checked again after it. The answer takes the connection of that check.
    /// A newer check or another window can change the pick or the code meanwhile. That ends this attempt, also when the card comes back.
    func send(card: VaultChoiceItem, code: String, seen route: SecretRouteState, isStillPicked: @escaping () -> Bool) async -> Bool {
        func isUsable(_ check: SecretRouteCheck) -> Bool {
            if check.state != route || check.isOutdated || check.pin == nil {
                notice = .routeChanged
            } else if !check.cards.items.contains(card) || !isStillPicked() {
                notice = .cardGone
            } else { return true }
            return false
        }
        return await run(seen: route) { check in
            guard isUsable(check) else { return false }
            switch await self.actions.confirmCard(card) {
            case .authorized: break
            case .cancelled:
                self.notice = .approvalCancelled
                return false
            case .denied, .unavailable:
                self.notice = .ownerNotConfirmed
                return false
            }
            guard self.mayContinue() else { return false }
            let current = await self.actions.checkRoute()
            guard self.mayContinue(), isUsable(current), let pin = current.pin else { return false }
            return await self.deliver { try await self.actions.answerCard(card, code, pin) }
        }
    }

    private func sendSealed(_ submission: InboxSecretSubmission, seen route: SecretRouteState) async -> Bool {
        guard !OnePasswordReference.looksLikeOne(submission.value ?? "") else {
            notice = .referenceRefused
            return false
        }
        return await run(seen: route) { check in
            guard let ticket = check.ticket, let pin = check.pin else {
                self.notice = .notSealed
                return false
            }
            let (ledger, key) = (self.ledger, self.key)
            return await self.deliver {
                try await self.actions.answerSealed(submission, ticket, pin) { ledger.setSealedSent(true, for: key) }
            }
        }
    }

    /// Declining sends no secret, so a locked route does not stop it.
    func decline() async -> Bool {
        guard !isSending else { return false }
        begin()
        defer { end() }
        return await deliver { try await self.actions.answer(InboxSecretSubmission(declined: true), nil) }
    }

    private func begin() {
        isSending = true
        ledger.beganAnswer(key)
    }

    private func end() {
        isSending = false
        ledger.endedAnswer(key, wentThrough: isAnswered)
    }

    private func run(seen route: SecretRouteState, _ work: (SecretRouteCheck) async -> Bool) async -> Bool {
        guard !isSending else { return false }
        // Also for a plain answer: the request may already have its one answer.
        guard !ledger.wasSealedSent(key) else {
            notice = .sealedUnclear
            return false
        }
        guard !route.locksInput else {
            notice = .routeLocked
            return false
        }
        begin()
        notice = nil
        defer { end() }
        let current = await actions.checkRoute()
        guard mayContinue() else { return false }
        guard current.state == route else {
            notice = .routeChanged
            return false
        }
        return await work(current)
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
            // Nothing left the phone.
            ledger.setSealedSent(false, for: key)
            notice = .routeChanged
            return false
        } catch let error as SealedAnswerError {
            notice = actions.isStillOpen() ? Self.notice(for: error) : .answeredElsewhere
            return false
        } catch {
            notice = actions.isStillOpen() && !Self.isClosedRequest(error) ? .sendFailed : .answeredElsewhere
            return false
        }
    }

    private static func notice(for error: SealedAnswerError) -> SecretFlowNotice {
        switch error {
        case .cancelled: .approvalCancelled
        case .ownerNotConfirmed: .ownerNotConfirmed
        case .notSealed: .notSealed
        case .referenceRefused: .referenceRefused
        case .unclear: .sealedUnclear
        }
    }

    static func isClosedRequest(_ error: any Error) -> Bool {
        let reason = (error as? LiveStructuredRPCError)?.reason ?? ""
        return ["already_answered", "not_found", "request_not_found", "agent_stopped", "secret_request_closed", "secret_request_not_open"].contains(reason)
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
