import SwiftUI

/// Desktop application candidate surfaced by `@app:` in the New Task composer.
public struct NewTaskMentionApp: Sendable, Equatable, Hashable, Identifiable {
    public var id: String { bundleID }
    public let bundleID: String
    public let name: String
    public let aliases: [String]

    public init(bundleID: String, name: String, aliases: [String] = []) {
        self.bundleID = bundleID
        self.name = name
        self.aliases = aliases
    }
}

/// Parsed response from `list_desktop_apps` (`crates/goat2-contracts/src/desktop_apps.rs`).
public struct NewTaskDesktopAppsListing: Sendable, Equatable {
    public let apps: [NewTaskMentionApp]
    public let computerUseEnabled: Bool
    public let unavailableReason: String?

    public init(
        apps: [NewTaskMentionApp],
        computerUseEnabled: Bool = true,
        unavailableReason: String? = nil
    ) {
        self.apps = apps
        self.computerUseEnabled = computerUseEnabled
        self.unavailableReason = unavailableReason
    }
}

/// Optional protocol implemented by `LiveGoatCoreClient` (and forwarding wrappers) so New Task `@app:`
/// can fetch running/installed CUA desktop apps via `list_desktop_apps` (never called on bare `@`).
public protocol NewTaskMentionAppsClientProtocol: Sendable {
    func listNewTaskDesktopAppsListing(environmentID: String) async throws -> NewTaskDesktopAppsListing
}

/// Pure trigger row builders for `NewTaskDraftComposer` (`$`, `@`, `/`) matching Desktop/RN ground truth.
public enum NewTaskComposerTriggerLogic {
    /// Canonical `@` capabilities matching RN `turnCapabilities.ts` & seq 877 ground truth
    /// (`goat-context://v1/capability/capability_phone`, never `phone-capability`).
    public static func capabilityCandidates(
        computerUnavailableReason: String? = nil
    ) -> [ComposerTriggerCandidate] {
        let computerUnavailable = computerUnavailableReason != nil
        return [
            ComposerTriggerCandidate(
                id: "capability:computer-use",
                kind: .capability,
                title: "Computer",
                subtitle: computerUnavailableReason ?? "See and use apps on this computer for this turn",
                symbol: "surface:computer",
                aliases: ["computer", "computer-use", "computer use", "desktop", "cua", "screen", "apps"],
                action: .insert("[Computer](goat-context://v1/capability/capability_computer-use)"),
                isInactive: computerUnavailable,
                isInert: computerUnavailable
            ),
            ComposerTriggerCandidate(
                id: "capability:browser",
                kind: .capability,
                title: "Browser",
                subtitle: "Use the built-in browser for this turn",
                symbol: "surface:browser",
                aliases: ["browser", "web", "preview"],
                action: .insert("[Browser](goat-context://v1/capability/capability_browser)")
            ),
            ComposerTriggerCandidate(
                id: "capability:phone",
                kind: .capability,
                title: "Phone",
                subtitle: "See and operate a connected device or simulator for this turn",
                symbol: "surface:phone",
                aliases: ["phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile"],
                action: .insert("[Phone](goat-context://v1/capability/capability_phone)")
            ),
        ]
    }

    public static func skillCandidates(_ skills: [GlobalSkillRecord]) -> [ComposerTriggerCandidate] {
        var seen: Set<String> = []
        return skills.compactMap { skill in
            guard skill.enabled else { return nil }
            let key = skill.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !key.isEmpty, seen.insert(key).inserted else { return nil }
            let aliases = [skill.displayName, skill.slug, skill.pluginName]
                .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty }
            return ComposerTriggerCandidate(
                id: "skill:\(skill.name)",
                kind: .skill,
                title: skill.name,
                subtitle: skill.description?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    ?? skill.displayName?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
                symbol: "cube",
                aliases: aliases,
                action: .insert("$\(skill.name)")
            )
        }
    }

    public static func appCandidates(_ apps: [NewTaskMentionApp]) -> [ComposerTriggerCandidate] {
        let allowed = CharacterSet.urlPathAllowed.subtracting(CharacterSet(charactersIn: "()"))
        return apps.compactMap { app in
            let bundle = app.bundleID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !bundle.isEmpty else { return nil }
            let label = app.name.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? bundle
            let safeLabel = label.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")")
            let encoded = bundle.addingPercentEncoding(withAllowedCharacters: allowed) ?? bundle
            var aliases = [bundle]
            for alias in app.aliases {
                let trimmed = alias.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty, !aliases.contains(trimmed) {
                    aliases.append(trimmed)
                }
            }
            return ComposerTriggerCandidate(
                id: "app:\(bundle)",
                kind: .app,
                title: label,
                subtitle: bundle == label ? nil : bundle,
                symbol: "desktopcomputer",
                aliases: aliases,
                action: .insert("[\(safeLabel)](goat-context://v1/app/\(encoded))")
            )
        }
    }

    public static func skillRows(
        trigger: ComposerTrigger,
        skills: [GlobalSkillRecord]
    ) -> [ComposerTriggerRow] {
        guard trigger.kind == .skill else { return [] }
        return rankComposerTriggerRows(trigger: trigger, candidates: skillCandidates(skills))
    }

    public static func mentionRows(
        trigger: ComposerTrigger,
        skills: [GlobalSkillRecord],
        apps: [NewTaskMentionApp],
        files: [FileSearchMatchItem],
        threads: [ThreadSummary],
        computerUnavailableReason: String?
    ) -> [ComposerTriggerRow] {
        guard trigger.kind == .path else { return [] }
        var candidates: [ComposerTriggerCandidate] = []
        candidates.append(contentsOf: capabilityCandidates(computerUnavailableReason: computerUnavailableReason))
        candidates.append(contentsOf: skillCandidates(skills))
        candidates.append(contentsOf: appCandidates(apps))
        candidates.append(contentsOf: ComposerMentionSource.fileCandidates(files))
        candidates.append(contentsOf: ComposerMentionSource.threadCandidates(threads))
        return rankComposerTriggerRows(trigger: trigger, candidates: candidates)
    }

    public static func slashRows(
        trigger: ComposerTrigger,
        skills: [GlobalSkillRecord],
        providerCommands: [(name: String, description: String?)]
    ) -> [ComposerTriggerRow] {
        guard trigger.kind == .slashCommand else { return [] }
        let commands = composerSlashCommandCandidates(
            query: trigger.query,
            atMessageStart: trigger.rangeStart == 0,
            hasThread: false,
            providerCommands: providerCommands
        )
        let skillCands = skillCandidates(skills)
        return rankComposerTriggerRows(trigger: trigger, candidates: commands + skillCands)
    }

    public static func needsSkills(for trigger: ComposerTrigger) -> Bool {
        switch trigger.kind {
        case .skill, .slashCommand:
            return true
        case .path:
            let parsed = parseMentionQuery(trigger.query)
            return parsed.prefix == .skill || (parsed.prefix == nil && !parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        case .pullRequest:
            return false
        }
    }

    public static func needsDesktopApps(for trigger: ComposerTrigger) -> Bool {
        guard trigger.kind == .path else { return false }
        // Seq 877 ground truth: never fetch desktop apps on bare `@`; only on explicit `@app:`.
        return parseMentionQuery(trigger.query).prefix == .app
    }

    public static func fileSearchQuery(for trigger: ComposerTrigger) -> String? {
        guard trigger.kind == .path else { return nil }
        return ComposerMentionSource.fileSearchQuery(for: trigger)
    }

    public static func threadSearchQuery(for trigger: ComposerTrigger) -> String? {
        guard trigger.kind == .path else { return nil }
        return ComposerMentionSource.threadSearchQuery(for: trigger)
    }
}

/// 30-second TTL cache for `rescan_global_skills` matching Desktop `composerSkillCatalogFeed.ts:10`.
@MainActor
final class NewTaskComposerSkillCache {
    static let shared = NewTaskComposerSkillCache()
    private static let ttl: TimeInterval = 30

    private struct Entry {
        let fetchedAt: Date
        let skills: [GlobalSkillRecord]
    }

    private var entries: [String: Entry] = [:]

    func skills(
        environmentID: String,
        cwd: String?,
        client: any GoatCoreClientProtocol,
        forceRefresh: Bool = false
    ) async throws -> [GlobalSkillRecord] {
        let key = "\(environmentID)|\(cwd ?? "")"
        let now = Date()
        if !forceRefresh, let cached = entries[key], now.timeIntervalSince(cached.fetchedAt) < Self.ttl {
            return cached.skills
        }
        guard let secClient = client as? any GoatSecondarySettingsClientProtocol else {
            return entries[key]?.skills ?? []
        }
        let inv = try await secClient.rescanGlobalSkills(
            environmentID: environmentID,
            threadID: nil,
            cwd: cwd,
            includeBuiltIn: true
        )
        entries[key] = Entry(fetchedAt: now, skills: inv.skills)
        return inv.skills
    }
}

/// 15-second TTL cache for `list_desktop_apps` so typing `@app:Safari` never fires an RPC per keystroke.
@MainActor
final class NewTaskComposerDesktopAppsCache {
    static let shared = NewTaskComposerDesktopAppsCache()
    private static let ttl: TimeInterval = 15

    private struct Entry {
        let fetchedAt: Date
        let listing: NewTaskDesktopAppsListing
    }

    private var entries: [String: Entry] = [:]

    func listing(
        environmentID: String,
        client: any NewTaskMentionAppsClientProtocol,
        forceRefresh: Bool = false
    ) async throws -> NewTaskDesktopAppsListing {
        let now = Date()
        if !forceRefresh, let cached = entries[environmentID], now.timeIntervalSince(cached.fetchedAt) < Self.ttl {
            return cached.listing
        }
        let fetched = try await client.listNewTaskDesktopAppsListing(environmentID: environmentID)
        entries[environmentID] = Entry(fetchedAt: now, listing: fetched)
        return fetched
    }
}

/// Floating `$`, `@`, `/` trigger popover for `NewTaskDraftComposer`.
struct NewTaskComposerFloatingMenus: View {
    @Bindable var viewModel: NewTaskDraftViewModel
    let cursorUTF16: Int
    let onNavigate: (GoatRoute) -> Void
    let onApplyText: (_ text: String, _ cursorUTF16: Int) -> Void

    @State private var dismissedKey: String?
    @State private var retryNonce: UInt64 = 0
    @State private var handledRetryNonce: UInt64 = 0
    @State private var skills: [GlobalSkillRecord] = []
    @State private var apps: [NewTaskMentionApp] = []
    @State private var computerUnavailableReason: String?
    @State private var files: [FileSearchMatchItem] = []
    @State private var threads: [ThreadSummary] = []
    @State private var isLoading = false
    @State private var errorMessage: String?

    private var trigger: ComposerTrigger? {
        guard !viewModel.isInteractionLocked else { return nil }
        guard let found = detectComposerTrigger(text: viewModel.text, cursorUTF16: cursorUTF16),
              found.kind != .pullRequest
        else { return nil }
        return found
    }

    private var triggerKey: String? {
        trigger.map { "\($0.kind.rawValue):\($0.rangeStart)" }
    }

    private var rows: [ComposerTriggerRow] {
        guard let trigger else { return [] }
        switch trigger.kind {
        case .skill:
            return NewTaskComposerTriggerLogic.skillRows(trigger: trigger, skills: skills)
        case .path:
            return NewTaskComposerTriggerLogic.mentionRows(
                trigger: trigger,
                skills: skills,
                apps: apps,
                files: files,
                threads: threads,
                computerUnavailableReason: computerUnavailableReason
            )
        case .slashCommand:
            return NewTaskComposerTriggerLogic.slashRows(
                trigger: trigger,
                skills: skills,
                providerCommands: []
            )
        case .pullRequest:
            return []
        }
    }

    private var loadKey: String {
        guard let trigger else { return "" }
        let envID = viewModel.project?.environmentId ?? viewModel.environment?.id ?? ""
        let projID = viewModel.project?.id ?? ""
        return "\(envID)|\(projID)|\(trigger.kind.rawValue)|\(trigger.query)|\(retryNonce)"
    }

    var body: some View {
        Group {
            if let trigger, triggerKey != dismissedKey {
                ComposerTriggerMenuView(
                    kind: trigger.kind,
                    rows: rows,
                    emptyMessage: errorMessage ?? composerTriggerEmptyMessage(
                        kind: trigger.kind,
                        isLoading: isLoading,
                        query: trigger.query
                    ),
                    errorMessage: errorMessage,
                    onSelect: { row in handleSelect(row, trigger: trigger) },
                    onDismiss: { dismissedKey = triggerKey },
                    onRetry: errorMessage != nil ? { retryNonce &+= 1 } : nil
                )
                .task(id: loadKey) {
                    let isRetry = retryNonce != handledRetryNonce
                    handledRetryNonce = retryNonce
                    await loadTriggerData(for: trigger, force: isRetry)
                }
            }
        }
        .onChange(of: triggerKey) { _, next in
            if next == nil || next != dismissedKey {
                dismissedKey = nil
            }
        }
    }

    private func handleSelect(_ row: ComposerTriggerRow, trigger: ComposerTrigger) {
        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.text)
        onApplyText(applied.text, applied.cursorUTF16)
        if case .clearToken(let command) = row.action {
            switch command {
            case "model":
                onNavigate(.newTaskModelPicker)
            case "status":
                onNavigate(.newTaskThreadSettings)
            default:
                break
            }
        }
    }

    private func loadTriggerData(for trigger: ComposerTrigger, force: Bool) async {
        errorMessage = nil
        let client = viewModel.flow.client
        let logicalEnvID = viewModel.project?.environmentId ?? viewModel.environment?.id ?? ""
        let transportEnvID = viewModel.fleetTarget?.transportEnvironmentId ?? logicalEnvID
        let cwd = (viewModel.workspace.worktreePath ?? viewModel.project?.workspaceRoot)?
            .trimmingCharacters(in: .whitespacesAndNewlines)

        let needsSkills = NewTaskComposerTriggerLogic.needsSkills(for: trigger)
        let needsApps = NewTaskComposerTriggerLogic.needsDesktopApps(for: trigger)
        let fileQuery = NewTaskComposerTriggerLogic.fileSearchQuery(for: trigger)
        let threadQuery = NewTaskComposerTriggerLogic.threadSearchQuery(for: trigger)

        if !needsApps { apps = [] }
        if fileQuery == nil { files = [] }
        if threadQuery == nil { threads = [] }

        guard needsSkills || needsApps || fileQuery != nil || threadQuery != nil else {
            isLoading = false
            return
        }

        isLoading = true
        defer { isLoading = false }

        if !force, fileQuery != nil || threadQuery != nil {
            try? await Task.sleep(for: .milliseconds(160))
            guard !Task.isCancelled else { return }
        }

        if needsApps, !logicalEnvID.isEmpty, let appsClient = client as? any NewTaskMentionAppsClientProtocol {
            do {
                let listing = try await NewTaskComposerDesktopAppsCache.shared.listing(
                    environmentID: logicalEnvID,
                    client: appsClient,
                    forceRefresh: force
                )
                guard !Task.isCancelled else { return }
                apps = listing.apps
                computerUnavailableReason = listing.unavailableReason
            } catch is CancellationError {
                return
            } catch {
                errorMessage = error.localizedDescription
            }
        }

        if needsSkills, !transportEnvID.isEmpty {
            do {
                let loaded = try await NewTaskComposerSkillCache.shared.skills(
                    environmentID: transportEnvID,
                    cwd: (viewModel.fleetTarget == nil && cwd?.isEmpty == false) ? cwd : nil,
                    client: client,
                    forceRefresh: force
                )
                guard !Task.isCancelled else { return }
                skills = loaded
            } catch is CancellationError {
                return
            } catch {
                if trigger.kind == .skill {
                    errorMessage = error.localizedDescription
                }
            }
        }

        if let fileQuery, let project = viewModel.project {
            do {
                let scope = FilesScope(
                    environmentId: project.environmentId,
                    projectId: project.id,
                    cwd: cwd?.isEmpty == true ? nil : cwd
                )
                let matched = try await client.searchFiles(scope: scope, query: fileQuery, limit: 20)
                guard !Task.isCancelled else { return }
                files = matched
            } catch is CancellationError {
                return
            } catch {
                if threadQuery == nil {
                    errorMessage = error.localizedDescription
                }
            }
        }

        if let threadQuery {
            do {
                let page = try await client.searchThreads(
                    query: ThreadSearchQuery(
                        query: threadQuery,
                        machineID: logicalEnvID.isEmpty ? nil : logicalEnvID,
                        cursor: nil,
                        limit: 12
                    )
                )
                guard !Task.isCancelled else { return }
                threads = page.items
            } catch is CancellationError {
                return
            } catch {
                if fileQuery == nil {
                    errorMessage = error.localizedDescription
                }
            }
        }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
