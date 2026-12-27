import Foundation
import Observation

/// The servers of one project on one computer.
@Observable
@MainActor
final class ProjectServersModel {
    /// A step the person has to agree to first.
    enum Prompt: Equatable {
        case remove(ProjectServerItem, confirm: String)
        case keep(ProjectServerItem)
        case stopAll
    }

    let environmentID: String
    let projectID: String

    /// Nil until the first answer.
    private(set) var page: ProjectServersPage?
    private(set) var isLoading = false
    /// The computer does not let this phone see them, so there is nothing to show.
    private(set) var isHidden = false
    /// A step is on its way.
    private(set) var isBusy = false
    /// The idle time of the open server was just started again. Nothing else on the page would show it.
    private(set) var isIdleReset = false
    /// What went wrong with the last step. It stays while the list is read again, which only shows where things stand now.
    private var stepProblem: String?
    private var listProblem: String?
    var problem: String? { stepProblem ?? listProblem }
    private(set) var openID: String?
    private(set) var output: ProjectServerOutput?
    private(set) var isReadingOutput = false
    private(set) var outputProblem: String?
    var prompt: Prompt?

    @ObservationIgnored private let client: any GoatProjectServersClientProtocol
    @ObservationIgnored private let rules: ProjectServersRules
    @ObservationIgnored private let makeID: () -> String
    @ObservationIgnored private var access = ProjectServersAccess()
    @ObservationIgnored private var listGeneration = 0
    @ObservationIgnored private var outputGeneration = 0

    init(
        environmentID: String, projectID: String, client: any GoatProjectServersClientProtocol, rules: ProjectServersRules = .core,
        makeID: @escaping () -> String = { UUID().uuidString }
    ) {
        self.environmentID = environmentID
        self.projectID = projectID
        self.client = client
        self.rules = rules
        self.makeID = makeID
    }

    var openServer: ProjectServerItem? { page?.servers.first { $0.id == openID } }

    func load(access: ProjectServersAccess? = nil) async {
        if let access { self.access = access }
        await readList()
    }

    /// The person asks for the list, so what went wrong before is over.
    func refresh() async {
        stepProblem = nil
        await readList()
    }

    /// False when a newer reading overtook this one, whose answer is then left out.
    @discardableResult
    private func readList() async -> Bool {
        listGeneration += 1
        let current = listGeneration
        isLoading = true
        listProblem = nil
        let answer: Result<ProjectServersPage, ProjectServersFailure> = await ask(.list(projectID: projectID)) { [rules, access] in
            rules.page(reply: $0, access: access)
        }
        guard current == listGeneration else { return false }
        isLoading = false
        switch answer {
        case .success(let next):
            page = next
            isHidden = false
            if !next.servers.contains(where: { $0.id == openID }) { openID = nil }
        case .failure(let failure):
            isHidden = failure.code != nil && rules.failure(failure.code) == "not_allowed"
            listProblem = shown(failure)
        }
        return true
    }

    func show(_ serverID: String) async {
        openID = serverID
        output = nil
        stepProblem = nil
        isIdleReset = false
        await readOutput()
    }

    func close() {
        outputGeneration += 1
        openID = nil
        prompt = nil
        output = nil
        outputProblem = nil
        isReadingOutput = false
    }

    func readOutput() async {
        guard let openID else { return }
        outputGeneration += 1
        let current = outputGeneration
        isReadingOutput = true
        outputProblem = nil
        let answer: Result<ProjectServerOutput, ProjectServersFailure> = await ask(.logs(serverID: openID)) { [rules] in
            rules.output(reply: $0)
        }
        guard current == outputGeneration else { return }
        isReadingOutput = false
        switch answer {
        case .success(let next): output = next
        case .failure(let failure): outputProblem = shown(failure)
        }
    }

    func choose(_ action: ProjectServerItem.Action, for server: ProjectServerItem) async {
        guard !isBusy, action.available else { return }
        if let confirm = action.confirm {
            prompt = .remove(server, confirm: confirm)
        } else {
            await perform(.act(serverID: server.id, action: action.action))
        }
    }

    /// Only turning it on asks first: from then on nothing but a person ends the server.
    func setKeepRunning(_ keepRunning: Bool, for server: ProjectServerItem) async {
        guard !isBusy, server.canKeep, server.keepRunning != keepRunning else { return }
        if keepRunning {
            prompt = .keep(server)
        } else {
            await perform(.keep(serverID: server.id, keepRunning: false))
        }
    }

    func stopAll() {
        if !isBusy, page?.canStopAll == true { prompt = .stopAll }
    }

    /// The alert may have cleared the prompt of the model already.
    func agree(to prompt: Prompt) async {
        self.prompt = nil
        switch prompt {
        case .remove(let server, _): await perform(.act(serverID: server.id, action: "remove"))
        case .keep(let server): await perform(.keep(serverID: server.id, keepRunning: true))
        case .stopAll: await perform(.stopAll(projectID: projectID))
        }
    }

    /// The list is read again after every step, a failed one too: a restart or a stop of all can end halfway.
    private func perform(_ step: ProjectServerStep) async {
        guard !isBusy else { return }
        isBusy = true
        isIdleReset = false
        stepProblem = nil
        let answer: Result<Bool, ProjectServersFailure> = await ask(step) { _ in true }
        if case .failure(let failure) = answer { stepProblem = shown(failure) }
        // Busy until the page shows a list from after the step.
        while await !readList() {}
        isBusy = false
        guard case .act(let serverID, let action) = step, openID == serverID else { return }
        isIdleReset = action == "open" && stepProblem == nil
        await readOutput()
    }

    private func shown(_ failure: ProjectServersFailure) -> String {
        guard !failure.isLocal else { return failure.message }
        return switch rules.failure(failure.code) {
        case "gone": ProjectServersText.gone()
        case "unsure": ProjectServersText.unsure(failure.message)
        default: failure.message
        }
    }

    private func ask<T>(_ step: ProjectServerStep, read: (String) -> T?) async -> Result<T, ProjectServersFailure> {
        guard let command = rules.command(step) else {
            return .failure(ProjectServersFailure(message: ProjectServersText.notSent(), isLocal: true))
        }
        do {
            let reply = try await client.sendProjectServerCommand(
                environmentID: environmentID, command: command, clientRequestID: makeID()
            )
            guard let value = read(reply) else {
                return .failure(ProjectServersFailure(message: ProjectServersText.unreadable(), isLocal: true))
            }
            return .success(value)
        } catch let failure as ProjectServersFailure {
            return .failure(failure)
        } catch {
            return .failure(ProjectServersFailure(message: error.localizedDescription))
        }
    }
}

/// The servers of the checkouts that Project overview shows, for each computer that this phone reaches itself and that has them.
@Observable
@MainActor
final class ProjectServersPageModel {
    /// A checkout the page shows.
    struct Checkout: Equatable, Sendable {
        let environmentID: String
        let projectID: String
        let computer: String
        /// The computer, with the folder when it holds several of these checkouts. Stop all is for one of them.
        let place: String
        let access: ProjectServersAccess
    }

    struct Entry: Identifiable {
        let checkout: Checkout
        let model: ProjectServersModel
        var id: String { checkout.environmentID + "|" + checkout.projectID }
    }

    private(set) var entries: [Entry] = []
    @ObservationIgnored private var generation = 0

    /// Reads the servers of exactly these checkouts, also when the computer came back or changed what this phone may do.
    func follow(_ checkouts: [Checkout], client: any GoatCoreClientProtocol) async {
        generation += 1
        let current = generation
        guard let client = client as? any GoatProjectServersClientProtocol else { return }
        var next: [Entry] = []
        for checkout in checkouts {
            guard await client.runsProjectServers(environmentID: checkout.environmentID) else { continue }
            let known = entries.first { $0.checkout.environmentID == checkout.environmentID && $0.checkout.projectID == checkout.projectID }
            let model = known?.model ?? ProjectServersModel(
                environmentID: checkout.environmentID, projectID: checkout.projectID, client: client
            )
            next.append(Entry(checkout: checkout, model: model))
        }
        guard current == generation else { return }
        entries = next
        for entry in next {
            Task { await entry.model.load(access: entry.checkout.access) }
        }
    }

    /// The one whose server is open in the sheet.
    var openEntry: Entry? { entries.first { $0.model.openServer != nil } }
}
