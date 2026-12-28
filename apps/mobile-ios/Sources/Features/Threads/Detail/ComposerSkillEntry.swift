import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Normalized skill entry shared across `$` (`ComposerSkillMenu`), `@skill:` (`ComposerMentionMenu`),
/// and `/skill:` (`ComposerSlashMenu`).
public struct ComposerSkillEntry: Identifiable, Sendable, Equatable, Hashable {
    /// Two harnesses can each have a skill of one name.
    public var id: String { "skill:\(source ?? scope)/\(harnessID ?? providerDriver ?? "")/\(name.lowercased())" }
    public let name: String
    public let displayName: String
    public let description: String?
    public let scope: String
    public let path: String
    public let enabled: Bool
    public let userInvocable: Bool
    public let pluginName: String?
    public let source: String?
    public let harnessID: String?
    public let alsoIn: [String]
    public let alsoInHarnesses: [String]
    public let aliases: [String]
    /// The driver of the provider that lists the skill. Nil for the computer's own list.
    public let providerDriver: String?

    public init(
        name: String,
        displayName: String? = nil,
        description: String? = nil,
        scope: String = "global",
        path: String = "",
        enabled: Bool = true,
        userInvocable: Bool = true,
        pluginName: String? = nil,
        source: String? = nil,
        harnessID: String? = nil,
        alsoIn: [String] = [],
        alsoInHarnesses: [String] = [],
        aliases: [String] = [],
        providerDriver: String? = nil
    ) {
        let shown = displayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.name = name
        self.displayName = shown.isEmpty ? name : shown
        self.description = description?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.scope = scope
        self.path = path
        self.enabled = enabled
        self.userInvocable = userInvocable
        self.pluginName = pluginName
        self.source = source
        self.harnessID = harnessID
        self.alsoIn = alsoIn
        self.alsoInHarnesses = alsoInHarnesses
        self.aliases = aliases
        self.providerDriver = providerDriver
    }

    init(_ record: GlobalSkillRecord) {
        let slug = record.slug?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.init(
            name: slug.isEmpty ? record.name.trimmingCharacters(in: .whitespacesAndNewlines) : slug, displayName: record.displayName,
            description: record.description, scope: record.scope, path: record.path, enabled: record.enabled, userInvocable: record.userInvocable,
            pluginName: record.pluginName, source: record.source, harnessID: record.harnessID, alsoIn: record.alsoIn,
            alsoInHarnesses: record.alsoInHarnesses, aliases: record.aliases
        )
    }

    init(_ record: LiveProviderSkillRecord) {
        self.init(
            name: record.name, displayName: record.displayName, description: record.shortDescription ?? record.description,
            scope: record.scope ?? "", path: record.path, enabled: record.enabled, userInvocable: record.userInvocable,
            pluginName: record.pluginName, source: record.source, harnessID: record.harnessID, alsoIn: record.alsoIn,
            alsoInHarnesses: record.alsoInHarnesses, aliases: record.aliases, providerDriver: record.driver
        )
    }

    public var isMenuEligible: Bool {
        enabled && userInvocable && !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var rankInput: FfiSkillRankInput {
        FfiSkillRankInput(
            name: name, displayName: displayName, description: description ?? "", aliases: aliases, path: path, scope: scope, source: source,
            harnessId: harnessID, alsoIn: alsoIn, alsoInHarnesses: alsoInHarnesses, pluginName: pluginName, providerDriver: providerDriver,
            enabled: enabled, userInvocable: userInvocable
        )
    }

    /// The skills GOAT itself brings (`composerCatalogRpc.ts`). They come after the others, and a skill of the same name replaces one.
    public static let builtInProviderSkills: [ComposerSkillEntry] = [
        builtIn("goat-discipline", "GOAT Discipline", "Classify work, prove before claiming, and verify before completion"),
        builtIn("goat-docs", "GOAT Docs", "Search and cite GOAT documentation"),
        builtIn("browser", "Browser", "Inspect and operate web pages in GOAT's built-in browser"),
        builtIn("computer-use", "Computer Use", "See and operate native desktop apps on this computer"),
        builtIn("phone-use", "Phone Use", "See and operate a connected iOS Simulator or Android device"),
    ]

    private static func builtIn(_ name: String, _ displayName: String, _ description: String) -> ComposerSkillEntry {
        ComposerSkillEntry(name: name, displayName: displayName, description: description, scope: "builtin", path: "goat:builtin/" + name)
    }

    /// GOAT writes the descriptions of its own skills. Any other description stays as its author wrote it.
    func localizedDescription(locale: Locale = GoatL10n.activeLocale) -> String? {
        guard path.hasPrefix("goat:builtin/") else { return description }
        return switch description {
        case "Classify work, prove before claiming, and verify before completion":
            GoatL10n.sourceText("Classify work, prove before claiming, and verify before completion", locale: locale)
        case "Search and cite GOAT documentation":
            GoatL10n.sourceText("Search and cite GOAT documentation", locale: locale)
        case "Inspect and operate web pages in GOAT's built-in browser":
            GoatL10n.sourceText("Inspect and operate web pages in GOAT's built-in browser", locale: locale)
        case "See and operate native desktop apps on this computer":
            GoatL10n.sourceText("See and operate native desktop apps on this computer", locale: locale)
        case "See and operate a connected iOS Simulator or Android device":
            GoatL10n.sourceText("See and operate a connected iOS Simulator or Android device", locale: locale)
        default: description
        }
    }

    public func localizedScopeBadge(locale: Locale = GoatL10n.activeLocale) -> String? {
        switch scope.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "builtin", "built_in", "built-in": return GoatL10n.sourceText("Built-in", locale: locale)
        case "goat": return "GOAT"
        case "repo", "repository": return GoatL10n.sourceText("Repo", locale: locale)
        case "project", "workspace", "local": return GoatL10n.sourceText("Project", locale: locale)
        case "global", "user", "personal", "agents": return GoatL10n.sourceText("Global", locale: locale)
        case "system": return GoatL10n.sourceText("System", locale: locale)
        case "codex": return "Codex"
        case "claude": return "Claude"
        case "antigravity": return "Antigravity"
        default: return nil
        }
    }

    public func triggerCandidate(locale: Locale = GoatL10n.activeLocale) -> ComposerTriggerCandidate {
        let description = localizedDescription(locale: locale) ?? ""
        let otherNames = [displayName.lowercased() == name.lowercased() ? nil : displayName, pluginName].compactMap { $0 } + aliases
        var candidate = ComposerTriggerCandidate(
            id: "skill:\(name)",
            kind: .skill,
            title: name,
            subtitle: description.isEmpty ? nil : description,
            symbol: "cube",
            aliases: otherNames.filter { !$0.isEmpty },
            action: .insert("$\(name)"),
            trailingBadge: localizedScopeBadge(locale: locale)
        )
        candidate.skill = rankInput
        return candidate
    }
}
