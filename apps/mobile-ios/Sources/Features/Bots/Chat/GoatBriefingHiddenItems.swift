import Foundation

public /// The briefing items this phone snoozed or muted. The host leaves an open briefing as it was, so a reload brings them back.
struct GoatBriefingHiddenItems {
    private struct State: Codable {
        var entries: [String: [String]] = [:]
        var order: [String] = []
    }

    private let defaults: UserDefaults
    private let storageKey = "goat.bot.briefing.hidden-items.v1"
    private let maxScopes = 256

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    func hide(_ cause: String, in id: String, environmentID: String = "", botID: String = "") {
        let key = scope(environmentID: environmentID, botID: botID, briefingID: id)
        mutate(scope: key) { state in
            var causes = Set(state.entries[key] ?? [])
            causes.insert(cause)
            state.entries[key] = Array(causes)
        }
    }

    /// Mute silences a source, so every item of it goes (web ProactiveBriefingCard.tsx handleMute).
    func hideSource(of item: GoatBotBriefingItem, in briefing: GoatBotBriefing, environmentID: String = "", botID: String = "") {
        let causes = briefing.items.filter {
            $0.causeKey == item.causeKey || (item.muteSourceID != nil && $0.muteSourceID == item.muteSourceID)
        }.map(\.causeKey)
        let key = scope(environmentID: environmentID, botID: botID, briefingID: briefing.id)
        mutate(scope: key) { state in
            state.entries[key] = Array(Set(state.entries[key] ?? []).union(causes))
        }
    }

    func filter(_ briefing: GoatBotBriefing?, environmentID: String = "", botID: String = "") -> GoatBotBriefing? {
        guard let briefing else { return nil }
        let key = scope(environmentID: environmentID, botID: botID, briefingID: briefing.id)
        let hidden = Set(read().entries[key] ?? [])
        guard !hidden.isEmpty else { return briefing }
        let items = briefing.items.filter { !hidden.contains($0.causeKey) }
        guard !items.isEmpty else { return nil }
        return GoatBotBriefing(id: briefing.id, kind: briefing.kind, title: briefing.title, summary: briefing.summary,
            items: items, trigger: briefing.trigger, sourcesScanned: briefing.sourcesScanned,
            incompleteSources: briefing.incompleteSources)
    }

    private func scope(environmentID: String, botID: String, briefingID: String) -> String {
        "\(environmentID)|\(botID)|\(briefingID)"
    }

    private func read() -> State {
        guard let data = defaults.data(forKey: storageKey), let state = try? JSONDecoder().decode(State.self, from: data) else {
            return State()
        }
        return state
    }

    private func mutate(scope: String, _ body: (inout State) -> Void) {
        var state = read()
        body(&state)
        state.order.removeAll { $0 == scope }
        state.order.append(scope)
        while state.order.count > maxScopes {
            let old = state.order.removeFirst()
            state.entries.removeValue(forKey: old)
        }
        if let data = try? JSONEncoder().encode(state) { defaults.set(data, forKey: storageKey) }
    }
}
