import Foundation
import Observation

/// Who gets what the person sends: a computer, and the AI provider set up on it.
struct AIDataRecipient: Equatable, Sendable {
    let computerID: String
    let computerName: String?
    /// The company and its product, "Anthropic (Claude)". Nil while the computer has not said which provider it uses.
    let provider: String?
    /// What an agreement is recorded under. Products of one company share it.
    let providerKey: String?
    /// Every id a notification may name this computer by. A thread that came through a hub has the hub's and its own.
    let aliases: [String]

    /// The first of drivers with a known company names it. Any other provider goes by its label.
    init(computerID: String, computerName: String?, drivers: [String?], label: String? = nil, aliases: [String?] = []) {
        self.aliases = aliases.compactMap(Self.clean).filter { $0 != computerID }
        self.computerID = computerID
        self.computerName = Self.clean(computerName)
        let drivers = drivers.compactMap(Self.clean)
        if let known = drivers.lazy.compactMap({ ConnectAppsAIProvider(providerID: $0) }).first {
            provider = known.company == known.name ? known.name : "\(known.company) (\(known.name))"
            providerKey = known.company.lowercased()
        } else {
            let name = drivers.lazy.compactMap { ThreadProviderNames.name(driver: $0) }.first ?? Self.clean(label) ?? drivers.first
            provider = name
            providerKey = name?.lowercased()
        }
    }

    private static func clean(_ text: String?) -> String? {
        guard let text = text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}

/// The providers the person agreed to, for each computer. Kept on this device.
@MainActor
@Observable
public final class AIDataConsentStore {
    public static let shared = AIDataConsentStore()
    private static let key = "goat.aiData.agreements"
    private static let aliasKey = "goat.aiData.computers"
    private static let unnamed = "unnamed"

    private var agreements: [String: [String]]
    @ObservationIgnored private var aliases: Set<String>
    @ObservationIgnored private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        agreements = defaults.dictionary(forKey: Self.key) as? [String: [String]] ?? [:]
        aliases = Set(defaults.stringArray(forKey: Self.aliasKey) ?? [])
    }

    var hasAgreements: Bool { !agreements.isEmpty }

    /// Any agreement for this computer.
    func covers(computerID: String) -> Bool { agreements[computerID]?.isEmpty == false }

    /// The same for the ids a notification carries, which may name the computer in another way than its composer does.
    func covers(anyOf ids: [String]) -> Bool { ids.contains { covers(computerID: $0) || aliases.contains($0) } }

    /// An agreement counts for the provider it named. Until a computer names its provider, any agreement for it counts.
    func covers(_ recipient: AIDataRecipient) -> Bool {
        guard let key = recipient.providerKey else { return covers(computerID: recipient.computerID) }
        return agreements[recipient.computerID]?.contains(key) == true
    }

    func agree(to recipient: AIDataRecipient) {
        if !covers(recipient) {
            agreements[recipient.computerID, default: []].append(recipient.providerKey ?? Self.unnamed)
            defaults.set(agreements, forKey: Self.key)
        }
        noteAliases(of: recipient)
    }

    /// A computer agreed to earlier can turn up under another id later.
    func noteAliases(of recipient: AIDataRecipient) {
        guard !aliases.isSuperset(of: recipient.aliases) else { return }
        aliases.formUnion(recipient.aliases)
        defaults.set(aliases.sorted(), forKey: Self.aliasKey)
    }

    func withdrawAll() {
        agreements = [:]
        aliases = []
        defaults.removeObject(forKey: Self.key)
        defaults.removeObject(forKey: Self.aliasKey)
    }
}
