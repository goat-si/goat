import Foundation

/// The rules in `HostSettings.memoryDreamAuthorizedProviders`, read and written as the host does
/// (`crates/goat2-host-memory/src/memory/dream/model_tier.rs:171-300`, web `MemoryDreamProviderConsent.tsx:28-69`):
/// - an empty list allows every connected provider;
/// - `!id` turns one provider off and wins over a plain `id`;
/// - `!*`, or a list of plain ids alone, allows only the ids it names.
public enum SettingsMemoryDreamConsentRules {
    static let onlyListed = "!*"

    static func normalized(_ list: [String]) -> [String] {
        var seen = Set<String>()
        return list.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    private static func allowsOnlyListed(_ entries: [String]) -> Bool {
        entries.contains(onlyListed) || (!entries.isEmpty && !entries.contains { $0.hasPrefix("!") })
    }

    public static func isAllowed(_ list: [String], provider: String) -> Bool {
        let id = provider.trimmingCharacters(in: .whitespacesAndNewlines)
        let entries = normalized(list)
        guard !id.isEmpty, !entries.contains("!\(id)") else { return false }
        return allowsOnlyListed(entries) ? entries.contains(id) : true
    }

    /// The list to save. Turning the last allowed provider off keeps `!*`, because an empty list would allow them all.
    public static func toggled(_ list: [String], provider: String, allowed: Bool) -> [String] {
        let id = provider.trimmingCharacters(in: .whitespacesAndNewlines)
        let entries = normalized(list)
        guard !id.isEmpty else { return entries }
        let others = entries.filter { $0 != id && $0 != "!\(id)" && $0 != onlyListed }
        if allowsOnlyListed(entries) { return [onlyListed] + others + (allowed ? [id] : []) }
        return others + (allowed ? [] : ["!\(id)"])
    }

    /// Provider ids a saved rule names, for a provider that is no longer connected.
    public static func namedProviders(_ list: [String]) -> [String] {
        normalized(normalized(list).map { $0.hasPrefix("!") ? String($0.dropFirst()) : $0 }).filter { $0 != "*" }
    }
}
