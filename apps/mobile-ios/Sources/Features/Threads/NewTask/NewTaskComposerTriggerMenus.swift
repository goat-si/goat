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
                title: GoatL10n.sourceText("Computer"),
                subtitle: computerUnavailableReason ?? GoatL10n.sourceText("See and use apps on this computer for this turn"),
                symbol: "surface:computer",
                aliases: ["computer", "computer-use", "computer use", "desktop", "cua", "screen", "apps"],
                action: .insert("[Computer](goat-context://v1/capability/capability_computer-use)"),
                isInactive: computerUnavailable,
                isInert: computerUnavailable
            ),
            ComposerTriggerCandidate(
                id: "capability:browser",
                kind: .capability,
                title: GoatL10n.sourceText("Browser"),
                subtitle: GoatL10n.sourceText("Use the built-in browser for this turn"),
                symbol: "surface:browser",
                aliases: ["browser", "web", "preview"],
                action: .insert("[Browser](goat-context://v1/capability/capability_browser)")
            ),
            ComposerTriggerCandidate(
                id: "capability:phone",
                kind: .capability,
                title: GoatL10n.sourceText("Phone"),
                subtitle: GoatL10n.sourceText("See and operate a connected device or simulator for this turn"),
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
                .replacingOccurrences(of: "`", with: "'")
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
        computerUnavailableReason: String?,
        bots: [ComposerTriggerCandidate] = []
    ) -> [ComposerTriggerRow] {
        guard trigger.kind == .path else { return [] }
        var candidates = bots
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
        providerCommands: [(name: String, description: String?)],
        providerDriver: String? = nil
    ) -> [ComposerTriggerRow] {
        guard trigger.kind == .slashCommand else { return [] }
        let commands = composerSlashCommandCandidates(
            query: trigger.query,
            atMessageStart: trigger.rangeStart == 0,
            hasThread: false,
            providerDriver: providerDriver,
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

extension NewTaskComposerTriggerLogic {
    private static func stateLabel(_ state: PrState) -> String {
        switch state {
        case .open: GoatL10n.sourceTextInContext("state", "Open")
        case .draft: GoatL10n.sourceText("Draft")
        case .merged: GoatL10n.sourceText("Merged")
        case .closed: GoatL10n.sourceText("Closed")
        }
    }

    static var pullRequestsUnavailable: String { GoatL10n.sourceText("Pull requests are unavailable for this project.") }

    /// `#` rows (RN `useComposerPullRequestSearch`, `state/queries.ts:223-269`): digits match the start of the number, words
    /// match the title and branches, newest first. A row inserts a link, since the wire format has no pull request record.
    static func pullRequestRows(trigger: ComposerTrigger, entries: [PullRequestListEntry], projectID: String) -> [ComposerTriggerRow] {
        guard trigger.kind == .pullRequest else { return [] }
        let query = trigger.query.lowercased()
        let words = query.split(whereSeparator: { $0 == "-" || $0 == "_" || $0.isWhitespace })
        var seen: Set<String> = []
        let candidates = entries
            .filter { entry in
                guard entry.projectId == projectID, seen.insert("\(entry.repository.lowercased())#\(entry.number)").inserted else { return false }
                if isNumber(query) { return "\(entry.number)".hasPrefix(query) }
                let text = "\(entry.title) \(entry.headBranch) \(entry.baseBranch)".lowercased()
                return words.allSatisfy { text.contains($0) }
            }
            .sorted { ($0.updatedAtMs, $0.number) > ($1.updatedAtMs, $1.number) }
            .prefix(20)
            .compactMap { entry -> ComposerTriggerCandidate? in
                guard let url = URL(string: entry.url), ["http", "https"].contains(url.scheme?.lowercased() ?? "") else { return nil }
                let link = url.absoluteString.replacingOccurrences(of: "(", with: "%28").replacingOccurrences(of: ")", with: "%29")
                return ComposerTriggerCandidate(
                    id: "pr:\(entry.id)", kind: .pullRequest, title: "#\(entry.number)",
                    subtitle: "\(stateLabel(entry.isDraft ? .draft : entry.state)) · \(entry.title)",
                    symbol: "arrow.triangle.pull", aliases: [], action: .insert("[#\(entry.number)](\(link))")
                )
            }
        return rankComposerTriggerRows(trigger: trigger, candidates: Array(candidates))
    }

    static func isNumber(_ query: String) -> Bool { query.allSatisfy { $0.isASCII && $0.isNumber } }

    /// The project's pull requests for `query`; a typed number missing from the page is asked for on its own.
    static func loadPullRequests(
        client: any GoatCoreClientProtocol, project: NewTaskProjectOption, query: String, refresh: Bool
    ) async throws -> [PullRequestListEntry] {
        let number = isNumber(query) ? Int(query) : nil
        let page = try await client.loadPullRequestList(request: PullRequestListRequest(
            environmentId: project.environmentId,
            controls: PullRequestListControls(state: .all, projectId: project.id, projectEnvironmentId: project.environmentId),
            query: isNumber(query) ? "" : query, limit: 50, refresh: refresh
        ))
        var entries = page.items
        if let number, number > 0, !entries.contains(where: { $0.number == number && $0.projectId == project.id }),
           let repository = entries.first(where: { $0.projectId == project.id })?.repository ?? repositoryName(project),
           let exact = try? await client.loadPullRequestDetailV2(target: GoatPullRequestTarget(
               environmentId: project.environmentId, projectId: project.id, repository: repository, number: number
           )).entry {
            entries.append(exact)
        }
        if entries.isEmpty, let error = page.errors.first { throw GoatCoreError.rpcFailure(message: error) }
        return entries
    }

    /// `owner/repo` from the host's `github.com/owner/repo` key.
    static func repositoryName(_ project: NewTaskProjectOption) -> String? {
        guard let parts = project.repositoryIdentity?.split(separator: "/"), parts.count >= 2 else { return nil }
        return (parts.count > 2 && parts[0].contains(".") ? parts.dropFirst() : parts[...]).joined(separator: "/")
    }

    /// The selected model's provider commands for the draft's folder. The catalog is keyed by the machine itself, also
    /// for a relayed one. Without a known provider there are none, never another provider's.
    static func providerCommands(
        client: any GoatCoreClientProtocol, environmentID: String, configuration: ComposerConfiguration?,
        models: [ComposerModelOption], cwd: String?
    ) -> (commands: [(name: String, description: String?)], driver: String?) {
        guard let configuration, let catalog = client as? any GoatCoreComposerCatalogProviding else { return ([], nil) }
        let model = ComposerModelOption.resolve(
            in: models, modelID: configuration.modelID, providerInstanceID: configuration.providerInstanceID
        )
        let instance = (model?.providerInstanceID ?? configuration.providerInstanceID)?.nilIfEmpty
        let driver = (model?.providerDriver ?? model?.providerLabel)?.lowercased().nilIfEmpty
        guard instance != nil || driver != nil else { return ([], nil) }
        let commands = catalog.cachedProviderSlashCommands(
            environmentID: environmentID, providerInstanceID: instance, driver: driver, cwd: cwd
        )
        return (commands.map { (name: $0.name, description: $0.description) }, instance == "codex" ? "codex" : driver)
    }
}

/// Floating `$`, `@`, `/`, `#` trigger popover for `NewTaskDraftComposer`.
struct NewTaskComposerFloatingMenus: View {
    @Bindable var viewModel: NewTaskDraftViewModel
    let cursorUTF16: Int
    let onNavigate: (GoatRoute) -> Void
    let onApplyText: (_ text: String, _ cursorUTF16: Int) -> Void

    @Environment(WorkspaceViewModel.self) private var workspace: WorkspaceViewModel?
    @State private var dismissedKey: String?
    @State private var retryNonce: UInt64 = 0
    @State private var handledRetryNonce: UInt64 = 0
    @State private var skills: [GlobalSkillRecord] = []
    @State private var apps: [NewTaskMentionApp] = []
    @State private var computerUnavailableReason: String?
    @State private var files: [FileSearchMatchItem] = []
    @State private var threads: [ThreadSummary] = []
    @State private var pullRequests: [PullRequestListEntry] = []
    @State private var isLoading = false
    @State private var errorMessage: String?

    private var trigger: ComposerTrigger? {
        guard !viewModel.isInteractionLocked else { return nil }
        return detectComposerTrigger(text: viewModel.composerTriggerText, cursorUTF16: cursorUTF16)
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
                computerUnavailableReason: computerUnavailableReason,
                bots: ComposerMentionSource.botCandidates(
                    workspace?.bots ?? [], environmentID: viewModel.project?.environmentId ?? viewModel.environment?.id ?? ""
                )
            )
        case .slashCommand:
            let provider = NewTaskComposerTriggerLogic.providerCommands(
                client: viewModel.flow.client,
                environmentID: viewModel.project?.environmentId ?? viewModel.environment?.id ?? "",
                configuration: viewModel.configuration,
                models: viewModel.availableModels,
                cwd: viewModel.workspaceCwd
            )
            return NewTaskComposerTriggerLogic.slashRows(
                trigger: trigger,
                skills: skills,
                providerCommands: provider.commands,
                providerDriver: provider.driver
            )
        case .pullRequest:
            return NewTaskComposerTriggerLogic.pullRequestRows(
                trigger: trigger, entries: pullRequests, projectID: viewModel.project?.id ?? ""
            )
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
                .environment(\.crossThreadBotAvatar, workspace?.botAvatarLoader)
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
        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.composerText)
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
        if trigger.kind == .pullRequest { return await loadPullRequests(query: trigger.query, force: force) }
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
    private func loadPullRequests(query: String, force: Bool) async {
        guard let project = viewModel.project, project.isGitRepository, !viewModel.isScratchDraft, !viewModel.isFleetDraft else {
            isLoading = false
            pullRequests = []
            errorMessage = NewTaskComposerTriggerLogic.pullRequestsUnavailable
            return
        }
        isLoading = true
        defer { if !Task.isCancelled { isLoading = false } }
        if !force { try? await Task.sleep(for: .milliseconds(160)) }
        guard !Task.isCancelled else { return }
        do {
            let found = try await NewTaskComposerTriggerLogic.loadPullRequests(
                client: viewModel.flow.client, project: project, query: query, refresh: force
            )
            if !Task.isCancelled { pullRequests = found }
        } catch {
            if !Task.isCancelled, !(error is CancellationError) { errorMessage = error.localizedDescription }
        }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
