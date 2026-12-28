import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Composer @ mentions (W5-P0-3, RN ThreadComposer.tsx:209,381 + use-composer-command-menu.ts:619-926)
/// mounting capabilities (`@Computer`, `@Browser`, `@Phone` with host CUA availability) AND all 4 live
/// categories (`@skill:`, `@app:` CUA desktop apps, `@file:`, `@thread:`).
public enum ComposerMentionSource {
    /// All 4 bare-@ categories (`category:skill`, `category:app`, `category:file`, `category:thread`)
    /// are wired to live native sources.
    public static let unsupportedCategoryIDs: Set<String> = []

    /// RN `@` capabilities (`Computer`, `Browser`, `Phone`, matching `use-composer-command-menu.ts:771-799`,
    /// `composerCapabilityItems.ts:62-66`, and `turnCapabilities.ts:25-39` canonical context hrefs).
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
                aliases: ["computer", "computer-use", "computer use", "desktop", "cua", "screen", "apps", "컴퓨터"],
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
                aliases: ["browser", "web", "preview", "브라우저"],
                action: .insert("[Browser](goat-context://v1/capability/capability_browser)")
            ),
            ComposerTriggerCandidate(
                id: "capability:phone",
                kind: .capability,
                title: GoatL10n.sourceText("Phone"),
                subtitle: GoatL10n.sourceText("See and operate a connected device or simulator for this turn"),
                symbol: "surface:phone",
                aliases: ["phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile", "폰", "휴대폰"],
                action: .insert("[Phone](goat-context://v1/phone-capability/capability_phone)")
            ),
        ]
    }

    public static func fileCandidates(_ matches: [FileSearchMatchItem]) -> [ComposerTriggerCandidate] {
        matches.map { match in
            let parent = (match.path as NSString).deletingLastPathComponent
            return ComposerTriggerCandidate(
                id: "file:\(match.path)",
                kind: .file,
                title: match.name,
                subtitle: parent.isEmpty ? nil : parent,
                symbol: match.kind == .directory ? "folder" : "doc",
                aliases: [match.path],
                action: .insert(serializeComposerFileLink(match.path))
            )
        }
    }

    /// Maps CUA desktop apps into `@app:` candidates carrying canonical `app_<hex>` context IDs
    /// (`packages/shared/src/appContextId.ts`), excluding any app ID that exceeds 61 UTF-8 bytes.
    public static func appCandidates(
        _ apps: [ComposerDesktopAppItem],
        locale: Locale = GoatL10n.activeLocale
    ) -> [ComposerTriggerCandidate] {
        return apps.flatMap { app -> [ComposerTriggerCandidate] in
            let windows = windowCandidates(appName: app.name, bundleID: app.bundleID ?? app.id, windows: app.windows)
            guard let ctxID = ComposerContextSerializer.appContextID(forAppID: app.id) else { return windows }
            let safeName = app.name
                .replacingOccurrences(of: "[", with: "(")
                .replacingOccurrences(of: "]", with: ")")
                .replacingOccurrences(of: "`", with: "'")
            var subtitleParts: [String] = []
            if app.running {
                subtitleParts.append(GoatL10n.sourceText("Running", locale: locale))
            }
            if app.alwaysAllowed {
                subtitleParts.append(GoatL10n.sourceText("Always allowed", locale: locale))
            } else if let bundleID = app.bundleID, !bundleID.isEmpty, bundleID != app.name {
                subtitleParts.append(bundleID)
            }
            let subtitle = subtitleParts.isEmpty ? nil : subtitleParts.joined(separator: " · ")
            var aliases = app.aliases
            if !aliases.contains(app.id) { aliases.append(app.id) }
            if let bundleID = app.bundleID, !aliases.contains(bundleID) { aliases.append(bundleID) }
            return [ComposerTriggerCandidate(
                id: "app:\(app.id)",
                kind: .app,
                title: app.name,
                subtitle: subtitle,
                symbol: "desktopcomputer",
                aliases: aliases,
                action: .insert("[\(safeName)](goat-context://v1/capability/\(ctxID))")
            )] + windows
        }
    }

    /// Maps live thread summaries into `@thread:` mention candidates inserting `[Title](goat-thread://v1/<rawThreadID>)`
    /// with pure raw thread IDs (stripping `goat2-remote:<node>:`) and registering origin machine metadata in
    /// `ComposerThreadMentionRegistry` so `ComposerContextSerializer` emits `kind: "thread"` with `machine` when remote.
    public static func threadCandidates(
        _ threads: [ThreadSummary],
        excludingThreadID: String? = nil
    ) -> [ComposerTriggerCandidate] {
        let here = excludingThreadID.flatMap(HostScopedThreadID.environmentID(from:))
        let excludedRaw = excludingThreadID.map { ComposerRemoteThreadIDParser.parse($0).rawThreadID }
        return threads.compactMap { thread in
            let parsed = ComposerRemoteThreadIDParser.parse(thread.id)
            let rawID = parsed.rawThreadID
            guard !rawID.isEmpty, rawID != excludedRaw else { return nil }
            let displayTitle = GoatThreadTitle.display(thread.title)
            let project = thread.projectLabel?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let machine = thread.machineName.trimmingCharacters(in: .whitespacesAndNewlines)
            let subtitle = [project, machine]
                .filter { !$0.isEmpty }
                .joined(separator: " · ")
            let safeLabel = displayTitle.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")")
                .replacingOccurrences(of: "`", with: "'")
            let resolvedMachineID = parsed.remoteNodeID
                ?? (thread.machineID.isEmpty ? parsed.scopedEnvironmentID : thread.machineID)
            ComposerThreadMentionRegistry.shared.register(
                rawThreadID: rawID,
                title: displayTitle,
                machineID: resolvedMachineID,
                machineName: machine.isEmpty ? nil : machine
            )
            // The link names another computer itself, because the registry is empty after a restart.
            let node = parsed.remoteNodeID ?? resolvedMachineID.flatMap { here == nil || here == $0 ? nil : $0 }
            let target = node.map { "goat2-remote:\($0):\(rawID)" } ?? rawID
            return ComposerTriggerCandidate(
                id: "thread:\(thread.id)",
                kind: .thread,
                title: displayTitle,
                subtitle: subtitle.isEmpty ? nil : subtitle,
                symbol: "text.bubble",
                aliases: [rawID, project, machine].filter { !$0.isEmpty },
                action: .insert("[\(safeLabel)](goat-thread://v1/\(target))")
            )
        }
    }

    /// True when `@` should query CUA desktop apps (`shouldFetchMobileComputerUseTargets` in RN
    /// `composerTriggerParity.ts:474-479`): NEVER on bare `@` or `@file:`/`@skill:`/`@thread:`,
    /// YES on `@app:` and `@window:` (even empty) and non-empty unprefixed queries.
    public static func shouldFetchApps(for trigger: ComposerTrigger) -> Bool {
        let parsed = parseMentionQuery(trigger.query)
        switch parsed.prefix {
        case .app?, .window?:
            return true
        case nil:
            return !parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        default:
            return false
        }
    }

    /// True when `@` should ensure the 30s-TTL skills catalog is loaded.
    public static func shouldLoadSkills(for trigger: ComposerTrigger) -> Bool {
        let parsed = parseMentionQuery(trigger.query)
        switch parsed.prefix {
        case .skill?:
            return true
        case nil:
            return !parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        default:
            return false
        }
    }

    /// The thread search query for an `@` trigger, or nil for none. Triggers on `@thread:` (even empty)
    /// and unprefixed typed queries matching RN `use-composer-command-menu.ts`.
    public static func threadSearchQuery(for trigger: ComposerTrigger) -> String? {
        let parsed = parseMentionQuery(trigger.query)
        switch parsed.prefix {
        case .thread?:
            return parsed.query
        case nil:
            return parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : parsed.query
        default:
            return nil
        }
    }

    /// Rows for an @ trigger across all wired categories and candidates.
    public static func rows(trigger: ComposerTrigger, candidates: [ComposerTriggerCandidate]) -> [ComposerTriggerRow] {
        rows(trigger: trigger, candidates: candidates, place: .none)
    }

    static func rows(trigger: ComposerTrigger, candidates: [ComposerTriggerCandidate], place: FfiSkillRankContext) -> [ComposerTriggerRow] {
        rankComposerTriggerRows(trigger: trigger, candidates: candidates, place: place)
            .filter { !unsupportedCategoryIDs.contains($0.id) }
    }

    /// The active @ (path) trigger at the caret, if any.
    public static func mentionTrigger(text: String, cursorUTF16: Int) -> ComposerTrigger? {
        guard let trigger = detectComposerTrigger(text: text, cursorUTF16: cursorUTF16), trigger.kind == .path else { return nil }
        return trigger
    }

    /// The query sent to file search: the typed text without a leading "file:" prefix.
    public static func fileQuery(for trigger: ComposerTrigger) -> String {
        let parsed = parseMentionQuery(trigger.query)
        return parsed.prefix == nil || parsed.prefix == .file ? parsed.query : ""
    }

    /// The file search this trigger runs, or nil for none. RN searches as soon as the prefix is `file:`, even with
    /// nothing typed after it, and for any typed unprefixed text; bare `@` shows capabilities & categories only.
    public static func fileSearchQuery(for trigger: ComposerTrigger) -> String? {
        let parsed = parseMentionQuery(trigger.query)
        switch parsed.prefix {
        case .file?:
            return parsed.query
        case nil:
            return parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : parsed.query
        default:
            return nil
        }
    }
}

/// Mounts `ComposerTriggerMenuView` above the capsule while an `@` trigger is active.
struct ComposerMentionMenu: View {
    @Environment(\.locale) private var locale
    @Environment(WorkspaceViewModel.self) private var workspace: WorkspaceViewModel?
    @Bindable var viewModel: ThreadDetailViewModel
    let skillCatalog: ComposerSkillCatalogController
    let cursorUTF16: Int
    let onApply: (_ text: String, _ cursorUTF16: Int) -> Void
    @State private var search: ComposerMentionSearch
    @State private var dismissedStart: Int?
    @State private var tabs: [RemoteBrowserTab] = []

    init(
        viewModel: ThreadDetailViewModel,
        skillCatalog: ComposerSkillCatalogController,
        cursorUTF16: Int,
        onApply: @escaping (_ text: String, _ cursorUTF16: Int) -> Void
    ) {
        self.viewModel = viewModel
        self.skillCatalog = skillCatalog
        self.cursorUTF16 = cursorUTF16
        self.onApply = onApply
        let vm = viewModel
        let fetchFiles: @Sendable (String) async throws -> [FileSearchMatchItem] = { query in
            let (client, threadID) = await MainActor.run { (vm.client, vm.threadID) }
            return try await client.searchFiles(threadID: threadID, query: query, limit: 20)
        }
        let fetchThreads: @Sendable (String) async throws -> [ThreadSummary] = { query in
            let client = await MainActor.run { vm.client }
            // Pass machineID: nil so cross-host `@thread:` mentions work across paired/fleet hosts.
            let page = try await client.searchThreads(
                query: ThreadSearchQuery(query: query, machineID: nil, cursor: nil, limit: 12)
            )
            return page.items
        }
        let fetchAppsClosure: (@Sendable () async throws -> ComposerDesktopAppsResult)?
        let fetchCuaClosure: (@Sendable () async -> ComposerComputerUseAvailability)?
        if viewModel.client is any GoatCoreComposerCatalogProviding {
            fetchAppsClosure = {
                let (client, envID, threadID) = await MainActor.run {
                    (vm.client, vm.resolvedComposerEnvironmentID, vm.threadID)
                }
                guard let catalog = client as? any GoatCoreComposerCatalogProviding else {
                    return ComposerDesktopAppsResult(apps: [])
                }
                return try await catalog.listDesktopAppsForComposer(environmentID: envID, threadID: threadID)
            }
            fetchCuaClosure = {
                let (client, envID) = await MainActor.run {
                    (vm.client, vm.resolvedComposerEnvironmentID)
                }
                guard let catalog = client as? any GoatCoreComposerCatalogProviding else {
                    return .available
                }
                return await catalog.fetchComputerUseAvailability(environmentID: envID)
            }
        } else {
            fetchAppsClosure = nil
            fetchCuaClosure = nil
        }
        _search = State(initialValue: ComposerMentionSearch(
            search: fetchFiles,
            searchThreads: fetchThreads,
            fetchApps: fetchAppsClosure,
            fetchCuaAvailability: fetchCuaClosure,
            excludingThreadIDProvider: { vm.threadID }
        ))
    }

    private var trigger: ComposerTrigger? {
        ComposerMentionSource.mentionTrigger(text: viewModel.composerTriggerText, cursorUTF16: cursorUTF16)
    }

    private var effectiveComputerUnavailableReason: String? {
        if ComposerPlanMode.isEnabled && viewModel.composerConfig.interactionMode == .plan {
            return GoatL10n.sourceText("Computer use is off in plan mode.", locale: locale)
        }
        return search.computerUnavailableReason
    }

    /// Typed text, `@skill:`, or a bare `@` that could list a skill as recent.
    private func needsSkills(_ trigger: ComposerTrigger) -> Bool {
        ComposerMentionSource.shouldLoadSkills(for: trigger) || (isBare(trigger) && ComposerMentionPicks.shared.hasPicked("skill"))
    }

    private func isBare(_ trigger: ComposerTrigger) -> Bool {
        trigger.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        Group {
            if let trigger, trigger.rangeStart != dismissedStart {
                let allCandidates = ComposerMentionSource.botCandidates(
                    workspace?.bots ?? [], environmentID: viewModel.resolvedComposerEnvironmentID, excludingThreadID: viewModel.threadID
                )
                + ComposerMentionSource.capabilityCandidates(
                    computerUnavailableReason: effectiveComputerUnavailableReason
                )
                + skillCatalog.skills.map { $0.triggerCandidate(locale: locale) }
                + ComposerMentionSource.tabCandidates(tabs, scope: viewModel.threadID)
                + search.candidates
                + (isBare(trigger) ? ComposerMentionSource.recentThreadCandidates(
                    workspace?.threads ?? [], picks: .shared, excludingThreadID: viewModel.threadID
                ) : [])
                + ComposerModelMentions.candidates(
                    query: trigger.query, models: viewModel.availableModels,
                    accounts: viewModel.modelAvailability.environment
                )
                let rows = ComposerMentionSource.rows(
                    trigger: trigger, candidates: allCandidates,
                    place: ComposerMentionPicks.shared.place(driver: viewModel.resolvedThreadProviderDriver)
                )
                ComposerTriggerMenuView(
                    kind: trigger.kind,
                    rows: rows,
                    emptyMessage: search.emptyMessage(for: trigger),
                    errorMessage: rows.isEmpty ? nil : search.errorMessage,
                    onSelect: { row in
                        ComposerMentionPicks.shared.record(row)
                        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.composerText)
                        onApply(applied.text, applied.cursorUTF16)
                    },
                    onDismiss: { dismissedStart = trigger.rangeStart },
                    onRetry: search.canRetry ? { Task { await search.retry() } } : nil
                )
                .environment(\.crossThreadBotAvatar, workspace?.botAvatarLoader)
                .task(id: MentionCatalogKey(
                    environmentID: viewModel.resolvedComposerEnvironmentID,
                    workspaceRoot: viewModel.resolvedWorkspaceRoot,
                    needsSkills: needsSkills(trigger)
                )) {
                    await search.refreshComputerUseAvailability()
                    if needsSkills(trigger) {
                        await skillCatalog.ensureLoaded(for: viewModel)
                    }
                }
                .task(id: viewModel.threadID) {
                    tabs = []
                    guard let live = viewModel.client as? any GoatCoreLivePreviewCalling else { return }
                    for await open in live.liveViewBrowserTabUpdates(
                        environmentID: viewModel.resolvedComposerEnvironmentID, threadID: viewModel.threadID
                    ) { tabs = open }
                }
                .task(id: MentionSearchKey(trigger: trigger, threadID: viewModel.threadID)) {
                    await search.load(
                        fileQuery: ComposerMentionSource.fileSearchQuery(for: trigger),
                        threadQuery: ComposerMentionSource.threadSearchQuery(for: trigger),
                        fetchApps: ComposerMentionSource.shouldFetchApps(for: trigger)
                    )
                }
            }
        }
        .onChange(of: trigger?.rangeStart) { _, start in
            if start != dismissedStart { dismissedStart = nil }
        }
        .onChange(of: viewModel.threadID) { _, _ in
            dismissedStart = nil
            search.reset()
        }
    }
}

private struct MentionCatalogKey: Hashable {
    let environmentID: String
    let workspaceRoot: String?
    let needsSkills: Bool
}

private struct MentionSearchKey: Hashable {
    let threadID: String
    let prefix: String?
    let fileQuery: String?
    let threadQuery: String?
    let fetchApps: Bool

    init(trigger: ComposerTrigger, threadID: String) {
        self.threadID = threadID
        prefix = parseMentionQuery(trigger.query).prefix?.rawValue
        fileQuery = ComposerMentionSource.fileSearchQuery(for: trigger)
        threadQuery = ComposerMentionSource.threadSearchQuery(for: trigger)
        fetchApps = ComposerMentionSource.shouldFetchApps(for: trigger)
    }
}
