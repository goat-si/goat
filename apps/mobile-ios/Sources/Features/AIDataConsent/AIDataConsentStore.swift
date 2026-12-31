import Foundation
import Observation

/// Who gets what the person sends: a computer, and the AI provider set up on it.
struct AIDataRecipient: Equatable, Sendable {
    struct Provider: Equatable, Sendable {
        /// The company and its product, "Anthropic (Claude)".
        let name: String
        /// What an agreement is recorded under. Products of one company share it.
        let key: String

        init(name: String, key: String? = nil) {
            self.name = name
            self.key = (key ?? name).lowercased()
        }

        /// False for the bare id of an account, which says nothing about the company behind it until the computer names its driver.
        var isKnown: Bool {
            ThreadProviderNames.name(driver: key) != nil || ConnectAppsAIProvider.allCases.contains { $0.company.lowercased() == key }
        }
    }

    let computerID: String
    let computerName: String?
    /// Empty while the computer has not said which provider it uses. More than one when the computer picks among them.
    let providers: [Provider]

    var namesKnownProvider: Bool { !providers.isEmpty && providers.allSatisfy(\.isKnown) }

    /// The same computer and providers. Their display names can arrive while the question is open, and ask nothing new.
    func isSame(as other: AIDataRecipient?) -> Bool {
        computerID == other?.computerID && Set(providers.map(\.key)) == other.map { Set($0.providers.map(\.key)) }
    }

    var provider: String? { providers.isEmpty ? nil : providers.map(\.name).formatted(.list(type: .or, width: .standard).locale(GoatL10n.activeLocale)) }

    init(computerID: String, computerName: String?, providers: [Provider]) {
        self.computerID = computerID
        self.computerName = Self.clean(computerName)
        self.providers = providers
    }

    /// The drivers go from the surest to the least sure. The first one that has a name is the provider, whatever comes after it.
    init(computerID: String, computerName: String?, drivers: [String?], label: String? = nil) {
        self.init(computerID: computerID, computerName: computerName, providers: Self.provider(drivers, label: label).map { [$0] } ?? [])
    }

    /// The label belongs to the first driver.
    private static func provider(_ drivers: [String?], label: String?) -> Provider? {
        let drivers = drivers.compactMap(clean), label = clean(label)
        for (index, driver) in drivers.enumerated() {
            if let known = ConnectAppsAIProvider(providerID: driver) {
                return Provider(name: known.company == known.name ? known.name : "\(known.company) (\(known.name))", key: known.company)
            }
            // A label is what the person or the computer calls the account. The driver is the same everywhere, so it is what counts.
            if let name = ThreadProviderNames.name(driver: driver) ?? (index == 0 ? label : nil) { return Provider(name: name, key: driver) }
        }
        return (drivers.first ?? label).map { Provider(name: $0) }
    }

    /// An image model is named "provider::model". Without a choice the computer takes one of its models, so each of their providers may get
    /// the description.
    init(imageModel: String?, among models: [String], computerID: String, computerName: String?) {
        var providers: [Provider] = []
        for model in Self.clean(imageModel).map({ [$0] }) ?? models {
            guard let provider = Self.provider([model.components(separatedBy: "::").first], label: nil),
                  !providers.contains(where: { $0.key == provider.key }) else { continue }
            providers.append(provider)
        }
        self.init(computerID: computerID, computerName: computerName, providers: providers)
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
    private static let unnamed = "unnamed"

    private var agreements: [String: [String]]
    @ObservationIgnored private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        agreements = defaults.dictionary(forKey: Self.key) as? [String: [String]] ?? [:]
    }

    var hasAgreements: Bool { !agreements.isEmpty }

    /// An agreement counts for the provider it named. One given while the provider was unknown counts only while it still is.
    func covers(_ recipient: AIDataRecipient) -> Bool {
        let given = agreements[recipient.computerID] ?? []
        return Self.keys(of: recipient).allSatisfy(given.contains)
    }

    func agree(to recipient: AIDataRecipient) {
        let given = agreements[recipient.computerID] ?? []
        let added = Self.keys(of: recipient).filter { !given.contains($0) }
        guard !added.isEmpty else { return }
        agreements[recipient.computerID] = given + added
        defaults.set(agreements, forKey: Self.key)
    }

    private static func keys(of recipient: AIDataRecipient) -> [String] {
        recipient.providers.isEmpty ? [unnamed] : recipient.providers.map(\.key)
    }

    func withdrawAll() {
        agreements = [:]
        defaults.removeObject(forKey: Self.key)
    }
}
