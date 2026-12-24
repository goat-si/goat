import Foundation

/// `@model` mentions (RN `composerModelMentions.ts` over `packages/goat2-client/src/shared/composerModelMentions.ts`).
/// A row inserts `model:<instance>/<model>`, the prompt text the agent reads.
enum ComposerModelMentions {
    /// One letter would fill the menu with models and push files out of it.
    static let minimumQueryLength = 2

    static func candidates(
        query: String,
        models: [ComposerModelOption],
        accounts: SettingsProviderEnvironment?
    ) -> [ComposerTriggerCandidate] {
        let parsed = parseMentionQuery(query)
        guard parsed.prefix == nil,
              parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).utf16.count >= minimumQueryLength else {
            return []
        }
        // Without provider status (a relayed machine) the catalog, which omits disabled providers, is all there is.
        let offered: [(model: ComposerModelOption, instance: String, driver: String)] = models.compactMap { model in
            guard let instance = model.providerInstanceID, !instance.isEmpty,
                  !model.isUnavailable, !model.isHidden, !model.isLegacy else { return nil }
            guard let accounts else { return (model, instance, "") }
            guard let account = accounts.providers.first(where: { $0.instanceID == instance }), isReady(account) else {
                return nil
            }
            return (model, instance, account.driver)
        }
        for words in searchQueries(parsed.query) {
            let tokens = words.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
            let matched = offered.filter { item in
                let names = [item.model.displayName, item.model.subtitle ?? "", item.model.providerLabel, item.driver]
                    .joined(separator: " ").lowercased()
                return tokens.allSatisfy { startsAWord($0, in: names) }
            }
            guard !matched.isEmpty else { continue }
            return matched.map { item in
                let mention = "model:\(item.instance)/\(item.model.id)"
                return ComposerTriggerCandidate(
                    id: mention,
                    kind: .model,
                    title: item.model.displayName,
                    subtitle: item.model.subtitle.map { "\(item.model.providerLabel) · \($0)" } ?? item.model.providerLabel,
                    symbol: "cpu",
                    aliases: [item.model.id],
                    action: .insert(mention)
                )
            }
        }
        return []
    }

    private static func isReady(_ account: SettingsProviderAccount) -> Bool {
        account.enabled && account.installed && (account.status ?? "ready") == "ready"
            && account.authStatus != "unauthenticated"
    }

    /// Mentions cannot hold many spaces, so `:`, `/` and `-` split words too, as in `@gpt:codex`.
    private static func searchQueries(_ query: String) -> [String] {
        let spaced = query.replacingOccurrences(of: "[:/]+", with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let unhyphenated = spaced.replacingOccurrences(of: "-+", with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard unhyphenated.filter({ !$0.isWhitespace }).count >= minimumQueryLength else { return [] }
        return spaced == unhyphenated ? [spaced] : [spaced, unhyphenated]
    }

    private static func startsAWord(_ token: String, in names: String) -> Bool {
        let pattern = "(?:^|[^\\p{L}\\p{N}])" + NSRegularExpression.escapedPattern(for: token)
        return names.range(of: pattern, options: .regularExpression) != nil
    }
}
