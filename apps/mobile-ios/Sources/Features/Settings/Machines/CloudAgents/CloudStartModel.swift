import Foundation
import Observation

/// A new cloud session, or a handoff that goes on from a session's branch.
@Observable
@MainActor
final class CloudStartModel: Identifiable {
    enum Check: Equatable {
        case none, checking
        case done(CloudRepositoryCheck)
        case failed(String)

        var state: String? {
            if case .done(let check) = self { check.state } else { nil }
        }
    }

    let isHandoff: Bool
    private(set) var form: CloudStartForm?
    private(set) var loadFailure: String?
    private(set) var projects: [CloudStartProject] = []
    private(set) var place: CloudStartPlace?
    private(set) var check: Check = .none
    /// The person starts although the access could not be verified.
    private(set) var isAgreed = false
    private(set) var isStarting = false
    private(set) var notice: String?
    /// An earlier start may be running. The person has to say that this one is meant as another.
    private(set) var asksForAnother = false
    var message = ""

    @ObservationIgnored private let environmentID: String
    @ObservationIgnored private let client: any GoatCloudAgentsClientProtocol
    @ObservationIgnored private let sessionRules: CloudAgentsRules
    @ObservationIgnored private let rules: CloudStartRules
    @ObservationIgnored private let held: CloudAgentsHeldSteps
    @ObservationIgnored private let now: () -> UInt64
    @ObservationIgnored private let makeID: () -> String
    @ObservationIgnored private var overview = ""
    @ObservationIgnored private var readTurn = 0
    @ObservationIgnored private var overviewTurn = 0
    @ObservationIgnored private var checkTurn = 0
    @ObservationIgnored private var checked: CloudStartChecked?

    init(
        environmentID: String, client: any GoatCloudAgentsClientProtocol, handoff: CloudStartPlace?, sessionRules: CloudAgentsRules,
        rules: CloudStartRules, held: CloudAgentsHeldSteps, now: @escaping () -> UInt64, makeID: @escaping () -> String
    ) {
        self.environmentID = environmentID
        self.client = client
        self.isHandoff = handoff != nil
        self.place = handoff
        self.sessionRules = sessionRules
        self.rules = rules
        self.held = held
        self.now = now
        self.makeID = makeID
    }

    /// The core refuses the same starts. This only keeps the button from promising one.
    var canStart: Bool {
        guard !isStarting, let form, form.problem == nil, !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return place == nil || check.state == "ready" || (check.state == "unverified" && isAgreed)
    }

    func load() async {
        guard !isStarting else { return }
        loadFailure = nil
        projects = await client.cloudAgentProjects(environmentID: environmentID)
        do {
            try await readAccounts()
        } catch {
            if form == nil { loadFailure = Self.message(error) } else { notice = Self.message(error) }
            return
        }
        await checkRepository()
    }

    func change(_ change: CloudStartChange) async {
        guard !isStarting, let before = form, let next = rules.form(overview: overview, choice: before.choice, change: change) else { return }
        form = next
        notice = nil
        guard next.choice.account != before.choice.account else { return }
        isAgreed = false
        await checkRepository()
    }

    func work(in place: CloudStartPlace?) async {
        guard !isStarting, !isHandoff, place != self.place else { return }
        self.place = place
        isAgreed = false
        notice = nil
        await checkRepository()
    }

    func agree() { isAgreed = true }

    /// Asks whether the account reaches the repository. The provider can name the account's models meanwhile, so the accounts are read
    /// again after it.
    func checkRepository(refresh: Bool = false) async {
        checkTurn += 1
        let turn = checkTurn
        checked = nil
        guard let place, let choice = form?.choice, let account = choice.account else {
            check = .none
            return
        }
        guard case .success(let request) = rules.request(overview: overview, step: .check(choice, place, refresh: refresh)) else {
            check = .none
            return
        }
        check = .checking
        do {
            let answer = try await send(request)
            guard turn == checkTurn else { return }
            guard let result = rules.check(answer: answer) else { throw CloudAgentsFailure(message: CloudAgentsText.unreadable()) }
            check = .done(result)
            checked = CloudStartChecked(account: account, place: place, state: result.state)
            // Without an answer the accounts stay as they were. A start reads them once more.
            try? await readAccounts()
        } catch {
            if turn == checkTurn { check = .failed(Self.message(error)) }
        }
    }

    func dismissQuestion() { asksForAnother = false }

    /// The session that started, or nil with the reason on the page. `isAnother`: the person knows that an earlier start may be running.
    func start(isAnother: Bool = false) async -> CloudAgentSession? {
        guard !isStarting else { return nil }
        isStarting = true
        notice = nil
        asksForAnother = false
        defer { isStarting = false }
        do {
            // The account can have lost the model since it was chosen, so the accounts are read right before the request is built.
            try await readAccounts()
            guard let choice = form?.choice else { return nil }
            let step = CloudStartStep.start(choice, message: message, place, check: checked, isAgreed: isAgreed)
            switch rules.request(overview: overview, step: step) {
            case .failure(let refusal):
                // The page names a choice that is gone next to where it is changed.
                notice = form?.problem == nil ? CloudStartText.refusal(refusal.code) : nil
                return nil
            case .success(let request):
                return try await run(request, isAnother: isAnother)
            }
        } catch {
            notice = Self.message(error)
            return nil
        }
    }

    /// The computer never runs one request id twice. It is kept until the outcome is known, also while the page is closed.
    private func run(_ request: String, isAnother: Bool) async throws -> CloudAgentSession? {
        let key = CloudAgentsHeldSteps.startKey(environmentID)
        if isAnother { held.steps[key] = nil }
        let earlier = held.steps[key]?.first
        let retry = rules.retry(earlier?.value.outcome, earlier?.key == request)
        guard retry != "ask" else {
            asksForAnother = true
            return nil
        }
        let repeated = retry == "repeat" ? earlier?.value : nil
        let requestID = repeated?.requestID ?? makeID()
        held.steps[key] = [request: .init(
            requestID: requestID, outcome: repeated?.outcome ?? sessionRules.stepOutcome("start", nil, nil), sentAt: now()
        )]
        do {
            let answer = try await send(request, requestID: requestID)
            guard let session = sessionRules.projection(answer: answer, overview: overview)?.sessions.first else {
                throw CloudAgentsFailure(message: CloudAgentsText.unreadable())
            }
            held.steps[key] = nil
            return session
        } catch let error as CloudAgentsFailure {
            let outcome = sessionRules.stepOutcome("start", error.code, repeated?.outcome)
            if outcome == "refused" {
                held.steps[key] = nil
                throw error
            }
            held.steps[key]?[request]?.outcome = outcome
            throw CloudAgentsFailure(message: CloudStartText.unsure(error.message), code: error.code)
        }
    }

    private func readAccounts() async throws {
        let request = CloudAgentStep.overview
        guard let json = sessionRules.requestJSON(request) else { throw CloudAgentsFailure(message: CloudAgentsText.notSent()) }
        readTurn += 1
        let turn = readTurn
        let answer = try await send(json)
        // An answer that was asked for later is already here, and it knows more.
        guard turn > overviewTurn else { return }
        // The choice is read after the wait, because the person can have changed it.
        guard let next = rules.form(overview: answer, choice: form?.choice ?? CloudStartChoice()) else {
            throw CloudAgentsFailure(message: CloudAgentsText.unreadable())
        }
        overview = answer
        overviewTurn = turn
        form = next
    }

    private func send(_ request: String, requestID: String? = nil) async throws -> String {
        try await client.sendCloudAgentStep(environmentID: environmentID, requestJSON: request, clientRequestID: requestID ?? makeID())
    }

    private static func message(_ error: any Error) -> String {
        (error as? CloudAgentsFailure)?.message ?? error.localizedDescription
    }
}
