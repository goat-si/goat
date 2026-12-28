import Foundation
import Observation

/// The steps without a definite answer. They outlive the page, so a step that is tried after the page was closed uses its old request id.
@MainActor
final class CloudAgentsHeldSteps {
    struct Step {
        let requestID: String
        /// The shared core's word for it.
        var outcome: String
        var sentAt: UInt64
    }

    static let shared = CloudAgentsHeldSteps()
    /// The one start of a computer without a definite answer, by its request.
    static func startKey(_ environmentID: String) -> String { environmentID + "|start|" }
    /// By computer and session, then by step.
    var steps: [String: [String: Step]] = [:]
}

/// The cloud sessions of one machine.
@Observable
@MainActor
final class CloudAgentsModel: Identifiable {
    enum LoadState: Equatable {
        case idle, loading, loaded
        case failed(String)
    }

    /// A step the person has to agree to first.
    struct Prompt: Equatable, Identifiable {
        let session: CloudAgentSession
        let action: CloudAgentSession.Action
        var id: String { session.id + action.id }
    }

    let environmentID: String
    private(set) var loadState: LoadState = .idle
    private(set) var sessions: [CloudAgentSession] = []
    private(set) var needsYou = 0
    private(set) var working = 0
    private(set) var nextCursor: String?
    private(set) var busySessionID: String?
    private(set) var notice: String?
    var prompt: Prompt?
    /// Dollars, as the person types them.
    var newLimit = ""

    @ObservationIgnored private let client: any GoatCloudAgentsClientProtocol
    @ObservationIgnored private let rules: CloudAgentsRules
    @ObservationIgnored private let startRules: CloudStartRules
    /// The start pages by the session they go on from. They outlive a page, so going back loses no text and a start that runs is seen again.
    @ObservationIgnored private var starts: [String: CloudStartModel] = [:]
    @ObservationIgnored private let makeID: () -> String
    @ObservationIgnored private var overview = ""
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private let held: CloudAgentsHeldSteps
    /// Milliseconds that only go up, while the phone sleeps too.
    @ObservationIgnored private let now: () -> UInt64

    init(
        environmentID: String, client: any GoatCloudAgentsClientProtocol, rules: CloudAgentsRules = .core,
        startRules: CloudStartRules = .core,
        held: CloudAgentsHeldSteps = .shared, now: @escaping () -> UInt64 = { clock_gettime_nsec_np(CLOCK_MONOTONIC) / 1_000_000 },
        makeID: @escaping () -> String = { UUID().uuidString }
    ) {
        self.environmentID = environmentID
        self.client = client
        self.rules = rules
        self.startRules = startRules
        self.held = held
        self.now = now
        self.makeID = makeID
    }

    func session(_ id: String) -> CloudAgentSession? { sessions.first { $0.id == id } }

    /// The page of a new session, or of a handoff from a session's repository and branch.
    func startPage(handoffFrom sessionID: String? = nil) -> CloudStartModel {
        let key = sessionID ?? ""
        if let open = starts[key] { return open }
        let from = sessionID.flatMap(session)
        let page = CloudStartModel(
            environmentID: environmentID, client: client,
            handoff: from.flatMap { from in from.repository.map { CloudStartPlace(repository: $0, branch: from.branch) } },
            sessionRules: rules, rules: startRules, held: held, now: now, makeID: makeID
        )
        starts[key] = page
        return page
    }

    /// Shows a session that just started, and gives up its start page.
    func add(_ session: CloudAgentSession, handoffFrom sessionID: String?) {
        starts[sessionID ?? ""] = nil
        sessions = [session] + sessions.filter { $0.id != session.id }
        loadState = .loaded
        recount()
    }

    func load() async {
        generation += 1
        let current = generation
        if sessions.isEmpty { loadState = .loading }
        notice = nil
        do {
            overview = try await send(.overview)
            let start = now()
            let page = try await projection(.list(cursor: nil))
            guard current == generation else { return }
            settleStart(before: start)
            show(page)
            loadState = .loaded
        } catch {
            guard current == generation else { return }
            if sessions.isEmpty { loadState = .failed(Self.message(error)) } else { notice = Self.message(error) }
        }
    }

    func loadMore() async {
        guard let cursor = nextCursor, loadState == .loaded else { return }
        let current = generation
        do {
            let page = try await projection(.list(cursor: cursor))
            guard current == generation, nextCursor == cursor else { return }
            let known = Set(sessions.map(\.id))
            sessions += page.sessions.filter { !known.contains($0.id) }
            nextCursor = page.nextCursor
            recount()
        } catch {
            if current == generation { notice = Self.message(error) }
        }
    }

    /// Asks the provider about one session. The machine stays asleep.
    func refresh(_ id: String) async {
        await change(id) {
            let start = self.now()
            let page = try await self.projection(.open(id: id))
            self.held.steps[self.heldKey(id)] = self.held.steps[self.heldKey(id)]?.filter {
                !self.rules.refreshSettles($0.value.outcome, start - min(start, $0.value.sentAt))
            }
            return page
        }
    }

    private func heldKey(_ id: String) -> String { environmentID + "|" + id }

    /// The computer lists a session before it asks the provider, so a list from after a start shows what became of it.
    private func settleStart(before listed: UInt64) {
        let key = CloudAgentsHeldSteps.startKey(environmentID)
        held.steps[key] = held.steps[key]?.filter { !rules.refreshSettles($0.value.outcome, listed - min(listed, $0.value.sentAt)) }
    }

    func choose(_ action: CloudAgentSession.Action, for session: CloudAgentSession) async {
        guard busySessionID == nil, action.available else { return }
        guard action.confirm == nil else {
            newLimit = ""
            prompt = Prompt(session: session, action: action)
            return
        }
        await perform(action.action, on: session.id, isAgreed: false, maxCostCents: nil)
    }

    func agree(to prompt: Prompt) async {
        let raises = prompt.action.action == "raise_budget"
        // The alert may have cleared the prompt of the model already.
        let cents = raises ? rules.limitCents(newLimit, prompt.session.maxCostCents) : nil
        self.prompt = nil
        if raises, cents == nil {
            notice = CloudAgentsText.limitTooLow()
            return
        }
        await perform(prompt.action.action, on: prompt.session.id, isAgreed: true, maxCostCents: cents)
    }

    private func perform(_ action: String, on id: String, isAgreed: Bool, maxCostCents: Int?) async {
        let session = heldKey(id), key = action + "|" + (maxCostCents.map(String.init) ?? "")
        await change(id) {
            let earlier = self.held.steps[session]?[key]
            let requestID = earlier?.requestID ?? self.makeID()
            // Held before it is sent, so a page that is closed meanwhile does not lose it.
            self.held.steps[session, default: [:]][key] = .init(
                requestID: requestID, outcome: earlier?.outcome ?? self.rules.stepOutcome(action, nil, nil),
                // The computer only repeats "unknown", so this try runs nothing.
                sentAt: earlier.flatMap { $0.outcome == "unknown" ? $0.sentAt : nil } ?? self.now()
            )
            let step = CloudAgentStep.act(id: id, action: action, isAgreed: isAgreed, maxCostCents: maxCostCents)
            do {
                let page = try await self.projection(step, requestID: requestID)
                self.held.steps[session]?[key] = nil
                // The answer may be the one of the earlier try, from long ago.
                guard earlier != nil else { return page }
                return (try? await self.projection(.open(id: id))) ?? page
            } catch let error as CloudAgentsFailure {
                let outcome = self.rules.stepOutcome(action, error.code, earlier?.outcome)
                if outcome == "refused" || outcome == "repeatable" {
                    self.held.steps[session]?[key] = nil
                } else {
                    self.held.steps[session]?[key]?.outcome = outcome
                }
                guard outcome != "refused" else { throw error }
                throw CloudAgentsFailure(message: CloudAgentsText.unsure(error.message), code: error.code)
            }
        }
    }

    private func change(_ id: String, _ step: () async throws -> CloudAgentsProjection) async {
        guard busySessionID == nil else { return }
        busySessionID = id
        notice = nil
        defer { busySessionID = nil }
        do {
            guard let next = try await step().sessions.first, let index = sessions.firstIndex(where: { $0.id == id }) else { return }
            sessions[index] = next
            recount()
        } catch {
            notice = Self.message(error)
        }
    }

    private func show(_ page: CloudAgentsProjection) {
        sessions = page.sessions
        nextCursor = page.nextCursor
        needsYou = page.needsYou
        working = page.working
    }

    /// The tones are the core's.
    private func recount() {
        needsYou = sessions.count { $0.badge.tone == "needs_you" }
        working = sessions.count { $0.badge.tone == "working" }
    }

    private func projection(_ step: CloudAgentStep, requestID: String? = nil) async throws -> CloudAgentsProjection {
        let answer = try await send(step, requestID: requestID)
        guard let page = rules.projection(answer: answer, overview: overview) else {
            throw CloudAgentsFailure(message: CloudAgentsText.unreadable())
        }
        return page
    }

    private func send(_ step: CloudAgentStep, requestID: String? = nil) async throws -> String {
        guard let request = rules.requestJSON(step) else {
            throw CloudAgentsFailure(message: CloudAgentsText.notSent(), code: "invalid_request")
        }
        return try await client.sendCloudAgentStep(
            environmentID: environmentID, requestJSON: request, clientRequestID: requestID ?? makeID()
        )
    }

    private static func message(_ error: any Error) -> String {
        (error as? CloudAgentsFailure)?.message ?? error.localizedDescription
    }
}
