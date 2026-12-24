import Foundation
import Observation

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
    @ObservationIgnored private let makeID: () -> String
    @ObservationIgnored private var overview = ""
    @ObservationIgnored private var generation = 0
    /// The request id of a step without a definite answer. Sending the step again uses it, so it never runs twice.
    @ObservationIgnored private var openRequests: [String: String] = [:]

    init(
        environmentID: String, client: any GoatCloudAgentsClientProtocol, rules: CloudAgentsRules = .core,
        makeID: @escaping () -> String = { UUID().uuidString }
    ) {
        self.environmentID = environmentID
        self.client = client
        self.rules = rules
        self.makeID = makeID
    }

    func session(_ id: String) -> CloudAgentSession? { sessions.first { $0.id == id } }

    func load() async {
        generation += 1
        let current = generation
        if sessions.isEmpty { loadState = .loading }
        notice = nil
        do {
            overview = try await send(.overview)
            let page = try await projection(.list(cursor: nil))
            guard current == generation else { return }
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
            needsYou += page.needsYou
            working += page.working
        } catch {
            if current == generation { notice = Self.message(error) }
        }
    }

    /// Asks the provider about one session. The machine stays asleep.
    func refresh(_ id: String) async {
        await change(id) { try await self.projection(.open(id: id)) }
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

    /// The new limit in cents. Nil until it is an amount above what the session has now.
    var newLimitCents: Int? { rules.limitCents(newLimit, prompt?.session.maxCostCents) }

    func agree(to prompt: Prompt) async {
        let raises = prompt.action.action == "raise_budget"
        let cents = raises ? newLimitCents : nil
        self.prompt = nil
        if raises, cents == nil {
            notice = CloudAgentsText.limitTooLow()
            return
        }
        await perform(prompt.action.action, on: prompt.session.id, isAgreed: true, maxCostCents: cents)
    }

    private func perform(_ action: String, on id: String, isAgreed: Bool, maxCostCents: Int?) async {
        let key = [id, action, maxCostCents.map(String.init) ?? ""].joined(separator: "|")
        let requestID = openRequests[key] ?? makeID()
        openRequests[key] = requestID
        await change(id) {
            let step = CloudAgentStep.act(id: id, action: action, isAgreed: isAgreed, maxCostCents: maxCostCents)
            do {
                let page = try await self.projection(step, requestID: requestID)
                self.openRequests[key] = nil
                return page
            } catch let error as CloudAgentsFailure {
                guard error.isDefinite else {
                    throw CloudAgentsFailure(message: CloudAgentsText.unsure(error.message), isDefinite: false)
                }
                self.openRequests[key] = nil
                throw error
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
            throw CloudAgentsFailure(message: CloudAgentsText.unreadable(), isDefinite: false)
        }
        return page
    }

    private func send(_ step: CloudAgentStep, requestID: String? = nil) async throws -> String {
        guard let request = rules.requestJSON(step) else {
            throw CloudAgentsFailure(message: CloudAgentsText.notSent(), isDefinite: true)
        }
        return try await client.sendCloudAgentStep(
            environmentID: environmentID, requestJSON: request, clientRequestID: requestID ?? makeID()
        )
    }

    private static func message(_ error: any Error) -> String {
        (error as? CloudAgentsFailure)?.message ?? error.localizedDescription
    }
}
