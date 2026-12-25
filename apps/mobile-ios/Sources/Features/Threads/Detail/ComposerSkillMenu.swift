import Foundation
import SwiftUI

/// Normalized skill entry shared across `$` (`ComposerSkillMenu`), `@skill:` (`ComposerMentionMenu`),
/// and `/skill:` (`ComposerSlashMenu`).
public struct ComposerSkillEntry: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "skill:\(name.lowercased())" }
    public let name: String
    public let displayName: String
    public let description: String?
    public let scope: String
    public let path: String
    public let enabled: Bool
    public let userInvocable: Bool
    public let pluginName: String?

    public init(
        name: String,
        displayName: String? = nil,
        description: String? = nil,
        scope: String = "global",
        path: String = "",
        enabled: Bool = true,
        userInvocable: Bool = true,
        pluginName: String? = nil
    ) {
        self.name = name
        self.displayName = (displayName?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
            ? displayName!.trimmingCharacters(in: .whitespacesAndNewlines)
            : name
        self.description = description?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.scope = scope
        self.path = path
        self.enabled = enabled
        self.userInvocable = userInvocable
        self.pluginName = pluginName
    }

    public var isMenuEligible: Bool {
        enabled && userInvocable && !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Canonical GOAT built-in provider skills (`packages/client-runtime/src/providerSkills.ts`).
    /// Appended after user/global/provider skills so any same-named custom skill wins.
    public static let builtInProviderSkills: [ComposerSkillEntry] = [
        ComposerSkillEntry(
            name: "goat-discipline",
            displayName: "GOAT Discipline",
            description: "Classify work, prove before claiming, and verify before completion",
            scope: "builtin",
            path: "goat:builtin/goat-discipline"
        ),
        ComposerSkillEntry(
            name: "browser",
            displayName: "Browser",
            description: "Inspect and operate web pages in GOAT's built-in browser",
            scope: "builtin",
            path: "goat:builtin/browser"
        ),
        ComposerSkillEntry(
            name: "computer-use",
            displayName: "Computer Use",
            description: "See and operate native desktop apps on this computer",
            scope: "builtin",
            path: "goat:builtin/computer-use"
        ),
        ComposerSkillEntry(
            name: "phone-use",
            displayName: "Phone Use",
            description: "See and operate a connected iOS Simulator or Android device",
            scope: "builtin",
            path: "goat:builtin/phone-use"
        ),
    ]

    /// GOAT writes the descriptions of its own skills. Any other description stays as its author wrote it.
    func localizedDescription(locale: Locale = GoatL10n.activeLocale) -> String? {
        guard path.hasPrefix("goat:builtin/") else { return description }
        return switch description {
        case "Classify work, prove before claiming, and verify before completion":
            GoatL10n.sourceText("Classify work, prove before claiming, and verify before completion", locale: locale)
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
        case "builtin": return GoatL10n.sourceText("Built-in", locale: locale)
        case "goat": return "GOAT"
        case "repo", "repository": return GoatL10n.sourceText("Repo", locale: locale)
        case "project", "workspace", "local": return GoatL10n.sourceText("Project", locale: locale)
        case "global", "user", "personal": return GoatL10n.sourceText("Global", locale: locale)
        case "system": return GoatL10n.sourceText("System", locale: locale)
        default: return nil
        }
    }

    public func triggerCandidate(locale: Locale = GoatL10n.activeLocale) -> ComposerTriggerCandidate {
        var aliases: [String] = []
        if displayName.lowercased() != name.lowercased() {
            aliases.append(displayName)
        }
        if let pluginName, !pluginName.isEmpty {
            aliases.append(pluginName)
        }
        let description = localizedDescription(locale: locale)
        return ComposerTriggerCandidate(
            id: "skill:\(name)",
            kind: .skill,
            title: name,
            subtitle: description?.isEmpty == false ? description : nil,
            symbol: "cube",
            aliases: aliases,
            action: .insert("$\(name)"),
            trailingBadge: localizedScopeBadge(locale: locale)
        )
    }
}

/// 30-second TTL skill catalog cache (`apps/web/src/composerSkillCatalogFeed.ts:10`) merging
/// `rescanGlobalSkills`, `HostFrame::Providers` skills, and built-in provider skills.
@MainActor
public final class ComposerSkillCatalogCache {
    public static let defaultTTLSeconds: TimeInterval = 30.0

    private struct CacheKey: Hashable {
        let environmentID: String
        let cwd: String
    }

    private struct CachedEntry {
        let globalSkills: [GlobalSkillRecord]
        let fetchedAt: Date
    }

    private let ttlSeconds: TimeInterval
    private let clock: () -> Date
    private var entries: [CacheKey: CachedEntry] = [:]

    public init(
        ttlSeconds: TimeInterval = ComposerSkillCatalogCache.defaultTTLSeconds,
        clock: @escaping () -> Date = { Date() }
    ) {
        self.ttlSeconds = ttlSeconds
        self.clock = clock
    }

    public func loadSkills(
        environmentID: String,
        cwd: String?,
        providerSkills: [LiveProviderSkillRecord] = [],
        includeBuiltIns: Bool = true,
        force: Bool = false,
        fetchGlobal: () async throws -> [GlobalSkillRecord]
    ) async throws -> [ComposerSkillEntry] {
        let key = CacheKey(
            environmentID: environmentID.trimmingCharacters(in: .whitespacesAndNewlines),
            cwd: cwd?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        )
        let now = clock()
        let globalRecords: [GlobalSkillRecord]
        if !force,
           let cached = entries[key],
           now.timeIntervalSince(cached.fetchedAt) < ttlSeconds {
            globalRecords = cached.globalSkills
        } else {
            let fetched = try await fetchGlobal()
            entries[key] = CachedEntry(globalSkills: fetched, fetchedAt: clock())
            globalRecords = fetched
        }
        return Self.mergeSkills(
            globalSkills: globalRecords,
            providerSkills: providerSkills,
            includeBuiltIns: includeBuiltIns
        )
    }

    public static func mergeSkills(
        globalSkills: [GlobalSkillRecord],
        providerSkills: [LiveProviderSkillRecord],
        includeBuiltIns: Bool = true
    ) -> [ComposerSkillEntry] {
        var combined: [ComposerSkillEntry] = []
        combined.reserveCapacity(globalSkills.count + providerSkills.count + ComposerSkillEntry.builtInProviderSkills.count)

        for record in globalSkills {
            let entry = ComposerSkillEntry(
                name: record.name,
                displayName: record.displayName,
                description: record.description,
                scope: record.scope,
                path: record.path,
                enabled: record.enabled,
                userInvocable: true,
                pluginName: record.pluginName
            )
            if entry.isMenuEligible {
                combined.append(entry)
            }
        }

        for record in providerSkills {
            let entry = ComposerSkillEntry(
                name: record.name,
                displayName: record.displayName,
                description: record.shortDescription ?? record.description,
                scope: record.scope ?? "project",
                path: record.path,
                enabled: record.enabled,
                userInvocable: record.userInvocable
            )
            if entry.isMenuEligible {
                combined.append(entry)
            }
        }

        if includeBuiltIns {
            combined.append(contentsOf: ComposerSkillEntry.builtInProviderSkills)
        }

        var seen = Set<String>()
        var deduped: [ComposerSkillEntry] = []
        deduped.reserveCapacity(combined.count)
        for skill in combined {
            let normalized = skill.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if seen.insert(normalized).inserted {
                deduped.append(skill)
            }
        }
        return deduped
    }

    public func invalidate(environmentID: String? = nil) {
        if let environmentID {
            entries = entries.filter { $0.key.environmentID != environmentID }
        } else {
            entries.removeAll()
        }
    }
}

/// Pure ranking & copy helpers for `$` skill trigger menus (EN/KO).
public enum ComposerSkillMenuLogic {
    public static func skillTrigger(text: String, cursorUTF16: Int) -> ComposerTrigger? {
        guard let trigger = detectComposerTrigger(text: text, cursorUTF16: cursorUTF16),
              trigger.kind == .skill else {
            return nil
        }
        return trigger
    }

    public static func rows(
        trigger: ComposerTrigger,
        skills: [ComposerSkillEntry],
        locale: Locale = GoatL10n.activeLocale
    ) -> [ComposerTriggerRow] {
        let candidates = skills.filter(\.isMenuEligible).map { $0.triggerCandidate(locale: locale) }
        return rankComposerTriggerRows(trigger: trigger, candidates: candidates)
    }

    public static func emptyMessage(
        trigger: ComposerTrigger,
        isLoading: Bool,
        errorMessage: String?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        if let errorMessage, !errorMessage.isEmpty {
            return errorMessage
        }
        if isLoading {
            return GoatL10n.sourceText("Loading skills…", locale: locale)
        }
        let trimmed = trigger.query.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty
            ? GoatL10n.sourceText("No skills found.", locale: locale)
            : GoatL10n.sourceText("No skills matching \"$\(trimmed)\".", locale: locale)
    }
}

/// Shared `@MainActor` controller holding one 30s-TTL skill catalog per `ThreadComposerBarView`
/// so `$`, `@skill:`, and `/skill:` share a single cached inventory without duplicate RPCs.
@MainActor
@Observable
final class ComposerSkillCatalogController {
    private(set) var skills: [ComposerSkillEntry] = ComposerSkillEntry.builtInProviderSkills
    private(set) var isLoading: Bool = false
    private(set) var errorMessage: String?
    @ObservationIgnored private let cache: ComposerSkillCatalogCache
    @ObservationIgnored private var generation: UInt64 = 0

    init(cache: ComposerSkillCatalogCache = ComposerSkillCatalogCache()) {
        self.cache = cache
    }

    func ensureLoaded(for viewModel: ThreadDetailViewModel, force: Bool = false) async {
        generation &+= 1
        let current = generation
        let envID = viewModel.resolvedComposerEnvironmentID
        let cwd = viewModel.resolvedWorkspaceRoot
        let providerInstanceID = viewModel.composerConfig.providerInstanceID
        let driver = viewModel.resolvedThreadProviderDriver
        let providerSkills = (viewModel.client as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderSkills(
                environmentID: envID,
                providerInstanceID: providerInstanceID,
                driver: driver,
                cwd: cwd
            ) ?? []

        // Immediately surface provider + built-in skills while rescan_global_skills runs.
        if skills.isEmpty || skills == ComposerSkillEntry.builtInProviderSkills {
            skills = ComposerSkillCatalogCache.mergeSkills(
                globalSkills: [],
                providerSkills: providerSkills,
                includeBuiltIns: true
            )
        }

        guard let secClient = viewModel.client as? any GoatSecondarySettingsClientProtocol else {
            skills = ComposerSkillCatalogCache.mergeSkills(
                globalSkills: [],
                providerSkills: providerSkills,
                includeBuiltIns: true
            )
            isLoading = false
            errorMessage = nil
            return
        }

        isLoading = true
        errorMessage = nil
        defer {
            if current == generation {
                isLoading = false
            }
        }
        do {
            let loaded = try await cache.loadSkills(
                environmentID: envID,
                cwd: cwd,
                providerSkills: providerSkills,
                includeBuiltIns: true,
                force: force,
                fetchGlobal: {
                    let snapshot = try await secClient.rescanGlobalSkills(
                        environmentID: envID,
                        threadID: viewModel.threadID,
                        cwd: cwd,
                        includeBuiltIn: true
                    )
                    return snapshot.skills
                }
            )
            guard current == generation, !Task.isCancelled else { return }
            skills = loaded
            errorMessage = nil
        } catch is CancellationError {
            return
        } catch {
            guard current == generation, !Task.isCancelled else { return }
            // Keep provider + built-in skills usable while surfacing the RPC error with Retry.
            skills = ComposerSkillCatalogCache.mergeSkills(
                globalSkills: [],
                providerSkills: providerSkills,
                includeBuiltIns: true
            )
            errorMessage = error.localizedDescription
        }
    }
}

/// Floating `$` skill picker mounted above the composer capsule in Thread & Side Chat (`W5-P0-1`).
struct ComposerSkillMenu: View {
    @Environment(\.locale) private var locale
    @Bindable var viewModel: ThreadDetailViewModel
    let catalog: ComposerSkillCatalogController
    let cursorUTF16: Int
    let onApply: (_ text: String, _ cursorUTF16: Int) -> Void
    @State private var dismissedStart: Int?

    private var trigger: ComposerTrigger? {
        ComposerSkillMenuLogic.skillTrigger(text: viewModel.composerTriggerText, cursorUTF16: cursorUTF16)
    }

    var body: some View {
        Group {
            if let trigger, trigger.rangeStart != dismissedStart {
                let rows = ComposerSkillMenuLogic.rows(
                    trigger: trigger,
                    skills: catalog.skills,
                    locale: locale
                )
                ComposerTriggerMenuView(
                    kind: .skill,
                    rows: rows,
                    emptyMessage: ComposerSkillMenuLogic.emptyMessage(
                        trigger: trigger,
                        isLoading: catalog.isLoading,
                        errorMessage: catalog.errorMessage,
                        locale: locale
                    ),
                    errorMessage: rows.isEmpty ? nil : catalog.errorMessage,
                    onSelect: { row in
                        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.composerText)
                        onApply(applied.text, applied.cursorUTF16)
                    },
                    onDismiss: { dismissedStart = trigger.rangeStart },
                    onRetry: catalog.errorMessage != nil
                        ? { Task { await catalog.ensureLoaded(for: viewModel, force: true) } }
                        : nil
                )
                .task(id: "\(viewModel.resolvedComposerEnvironmentID)::\(viewModel.resolvedWorkspaceRoot ?? "")::\(trigger.rangeStart)") {
                    await catalog.ensureLoaded(for: viewModel)
                }
            }
        }
        .onChange(of: trigger?.rangeStart) { _, start in
            if start != dismissedStart { dismissedStart = nil }
        }
        .onChange(of: viewModel.threadID) { _, _ in
            dismissedStart = nil
        }
    }
}
