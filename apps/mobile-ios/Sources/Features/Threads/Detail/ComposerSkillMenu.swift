import Foundation
import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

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

    public nonisolated static func mergeSkills(
        globalSkills: [GlobalSkillRecord],
        providerSkills: [LiveProviderSkillRecord],
        includeBuiltIns: Bool = true
    ) -> [ComposerSkillEntry] {
        let own = globalSkills.map { ComposerSkillEntry($0) }
        let turnedOff = Dictionary(grouping: own.filter { !$0.isMenuEligible }, by: { $0.name.lowercased() })
        let listed = providerSkills.map { ComposerSkillEntry($0) }.filter { skill in
            guard skill.isMenuEligible else { return false }
            // A skill turned off on the computer hides the copies of the providers. The shared ranking knows which ones are copies.
            guard let off = turnedOff[skill.name.lowercased()] else { return true }
            return !composerRankSkillMenu(query: "", skills: (off + [skill]).map(\.rankInput), context: .none).isEmpty
        }
        let combined = own.filter(\.isMenuEligible) + listed
        guard includeBuiltIns else { return combined }
        let names = Set((own + listed).map { $0.name.lowercased() })
        return combined + ComposerSkillEntry.builtInProviderSkills.filter { !names.contains($0.name) }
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
        rows(trigger: trigger, skills: skills, place: .none, locale: locale)
    }

    static func rows(
        trigger: ComposerTrigger, skills: [ComposerSkillEntry], place: FfiSkillRankContext, locale: Locale
    ) -> [ComposerTriggerRow] {
        ComposerSkillZones.rows(
            query: trigger.query, candidates: skills.map { $0.triggerCandidate(locale: locale) }, place: place, locale: locale
        )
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
                    place: ComposerMentionPicks.shared.place(driver: viewModel.resolvedThreadProviderDriver),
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
                        ComposerMentionPicks.shared.record(row)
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
