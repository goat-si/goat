import SwiftUI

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
                title: "Computer",
                subtitle: computerUnavailableReason ?? "See and use apps on this computer for this turn",
                symbol: "surface:computer",
                aliases: ["computer", "computer-use", "computer use", "desktop", "cua", "screen", "apps", "컴퓨터"],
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
                aliases: ["browser", "web", "preview", "브라우저"],
                action: .insert("[Browser](goat-context://v1/capability/capability_browser)")
            ),
            ComposerTriggerCandidate(
                id: "capability:phone",
                kind: .capability,
                title: "Phone",
                subtitle: "See and operate a connected device or simulator for this turn",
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
        let isKo = GoatL10n.isKoreanLocale(locale)
        return apps.compactMap { app in
            guard let ctxID = ComposerContextSerializer.appContextID(forAppID: app.id) else { return nil }
            let safeName = app.name
                .replacingOccurrences(of: "[", with: "(")
                .replacingOccurrences(of: "]", with: ")")
            var subtitleParts: [String] = []
            if app.running {
                subtitleParts.append(isKo ? "실행 중" : "Running")
            }
            if app.alwaysAllowed {
                subtitleParts.append(isKo ? "항상 허용" : "Always allowed")
            } else if let bundleID = app.bundleID, !bundleID.isEmpty, bundleID != app.name {
                subtitleParts.append(bundleID)
            }
            let subtitle = subtitleParts.isEmpty ? nil : subtitleParts.joined(separator: " · ")
            var aliases = app.aliases
            if !aliases.contains(app.id) { aliases.append(app.id) }
            if let bundleID = app.bundleID, !aliases.contains(bundleID) { aliases.append(bundleID) }
            return ComposerTriggerCandidate(
                id: "app:\(app.id)",
                kind: .app,
                title: app.name,
                subtitle: subtitle,
                symbol: "desktopcomputer",
                aliases: aliases,
                action: .insert("[\(safeName)](goat-context://v1/capability/\(ctxID))")
            )
        }
    }

    /// Maps live thread summaries into `@thread:` mention candidates inserting `[Title](goat-thread://v1/<rawThreadID>)`
    /// and registering machine metadata in `ComposerThreadMentionRegistry` so `ComposerContextSerializer` emits
    /// `kind: "thread"` `ComposerContextRecord` payloads (including remote `machine` when cross-host).
    public static func threadCandidates(
        _ threads: [ThreadSummary],
        excludingThreadID: String? = nil
    ) -> [ComposerTriggerCandidate] {
        let excludedRaw = excludingThreadID.map { HostScopedThreadID.rawThreadID(from: $0) }
        return threads.compactMap { thread in
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            guard !rawID.isEmpty, rawID != excludedRaw else { return nil }
            let title = thread.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let displayTitle = title.isEmpty ? rawID : title
            let project = thread.projectLabel?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let machine = thread.machineName.trimmingCharacters(in: .whitespacesAndNewlines)
            let subtitle = [project, machine]
                .filter { !$0.isEmpty }
                .joined(separator: " · ")
            let safeLabel = displayTitle.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")")
            ComposerThreadMentionRegistry.shared.register(
                rawThreadID: rawID,
                title: displayTitle,
                machineID: thread.machineID.isEmpty ? nil : thread.machineID,
                machineName: machine.isEmpty ? nil : machine
            )
            return ComposerTriggerCandidate(
                id: "thread:\(thread.id)",
                kind: .thread,
                title: displayTitle,
                subtitle: subtitle.isEmpty ? nil : subtitle,
                symbol: "text.bubble",
                aliases: [rawID, project, machine].filter { !$0.isEmpty },
                action: .insert("[\(safeLabel)](goat-thread://v1/\(rawID))")
            )
        }
    }

    /// True when `@` should query CUA desktop apps (`shouldFetchMobileComputerUseTargets` in RN
    /// `composerTriggerParity.ts:474-479`): NEVER on bare `@` or `@file:`/`@skill:`/`@thread:`,
    /// YES on `@app:` (even empty) and non-empty unprefixed queries.
    public static func shouldFetchApps(for trigger: ComposerTrigger) -> Bool {
        let parsed = parseMentionQuery(trigger.query)
        switch parsed.prefix {
        case .app?:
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
        rankComposerTriggerRows(trigger: trigger, candidates: candidates)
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

/// Async mention search behind the @ menu (files, threads, and CUA desktop apps): results of the newest
/// query, or its error with Retry. An error is shown as the error, never as an empty result.
@MainActor
@Observable
final class ComposerMentionSearch {
    typealias Sleep = @Sendable (Duration) async throws -> Void

    /// RN `COMPOSER_PATH_SEARCH_DEBOUNCE_MS` (`state/queries.ts:108,524`).
    static let debounceDuration: Duration = .milliseconds(200)

    private(set) var candidates: [ComposerTriggerCandidate] = []
    private(set) var isLoading = false
    private(set) var errorMessage: String?
    private(set) var computerUnavailableReason: String?
    private var lastQuery: String?
    private var lastThreadQuery: String?
    private var lastFetchApps = false
    private var generation: UInt64 = 0
    @ObservationIgnored private let debounceDuration: Duration
    @ObservationIgnored private let sleep: Sleep
    @ObservationIgnored private let search: @Sendable (String) async throws -> [FileSearchMatchItem]
    @ObservationIgnored private let searchThreads: (@Sendable (String) async throws -> [ThreadSummary])?
    @ObservationIgnored private let fetchApps: (@Sendable () async throws -> ComposerDesktopAppsResult)?
    @ObservationIgnored private let fetchCuaAvailability: (@Sendable () async -> ComposerComputerUseAvailability)?
    @ObservationIgnored private let excludingThreadID: String?
    private var hasCheckedCuaAvailability = false

    init(
        debounceDuration: Duration = ComposerMentionSearch.debounceDuration,
        sleep: @escaping Sleep = { try await Task.sleep(for: $0) },
        search: @escaping @Sendable (String) async throws -> [FileSearchMatchItem],
        searchThreads: (@Sendable (String) async throws -> [ThreadSummary])? = nil,
        fetchApps: (@Sendable () async throws -> ComposerDesktopAppsResult)? = nil,
        fetchCuaAvailability: (@Sendable () async -> ComposerComputerUseAvailability)? = nil,
        excludingThreadID: String? = nil
    ) {
        self.debounceDuration = debounceDuration
        self.sleep = sleep
        self.search = search
        self.searchThreads = searchThreads
        self.fetchApps = fetchApps
        self.fetchCuaAvailability = fetchCuaAvailability
        self.excludingThreadID = excludingThreadID
    }

    var canRetry: Bool {
        errorMessage != nil && (lastQuery != nil || lastThreadQuery != nil || lastFetchApps)
    }

    func checkComputerUseAvailabilityIfNeeded() async {
        guard !hasCheckedCuaAvailability, let fetchCuaAvailability else { return }
        hasCheckedCuaAvailability = true
        let availability = await fetchCuaAvailability()
        computerUnavailableReason = availability.isAvailable ? nil : availability.unavailableReason
    }

    func load(_ query: String?) async {
        await runLoad(fileQuery: query, threadQuery: nil, fetchApps: false, debounce: true)
    }

    func load(fileQuery: String?, threadQuery: String?, fetchApps: Bool = false) async {
        await runLoad(fileQuery: fileQuery, threadQuery: threadQuery, fetchApps: fetchApps, debounce: true)
    }

    func retry() async {
        await runLoad(fileQuery: lastQuery, threadQuery: lastThreadQuery, fetchApps: lastFetchApps, debounce: false)
    }

    private func runLoad(fileQuery: String?, threadQuery: String?, fetchApps shouldFetchApps: Bool, debounce: Bool) async {
        generation &+= 1
        let current = generation
        lastQuery = fileQuery
        lastThreadQuery = threadQuery
        lastFetchApps = shouldFetchApps
        candidates = []
        errorMessage = nil
        let effectiveThreadQuery = searchThreads != nil ? threadQuery : nil
        let effectiveFetchApps = shouldFetchApps && fetchApps != nil
        guard fileQuery != nil || effectiveThreadQuery != nil || effectiveFetchApps else {
            isLoading = false
            return
        }
        isLoading = true
        defer {
            if current == generation {
                isLoading = false
            }
        }
        do {
            if debounce, debounceDuration > .zero {
                try await sleep(debounceDuration)
                guard current == generation, !Task.isCancelled else { return }
            }
            var combined: [ComposerTriggerCandidate] = []
            if let fileQuery {
                let matches = try await search(fileQuery)
                guard current == generation, !Task.isCancelled else { return }
                combined.append(contentsOf: ComposerMentionSource.fileCandidates(matches))
            }
            if let effectiveThreadQuery, let searchThreads {
                do {
                    let threads = try await searchThreads(effectiveThreadQuery)
                    guard current == generation, !Task.isCancelled else { return }
                    combined.append(contentsOf: ComposerMentionSource.threadCandidates(
                        threads,
                        excludingThreadID: excludingThreadID
                    ))
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    if fileQuery == nil && !effectiveFetchApps {
                        throw error
                    }
                    GoatCoreLog.warning("ComposerMentionSearch secondary thread lookup failed: \(error.localizedDescription)")
                }
            }
            if effectiveFetchApps, let fetchApps {
                do {
                    let appsResult = try await fetchApps()
                    guard current == generation, !Task.isCancelled else { return }
                    if !appsResult.computerUseEnabled, let reason = appsResult.unavailableReason {
                        computerUnavailableReason = reason
                    }
                    if appsResult.computerUseEnabled {
                        combined.append(contentsOf: ComposerMentionSource.appCandidates(appsResult.apps))
                    } else if fileQuery == nil && effectiveThreadQuery == nil, let reason = appsResult.unavailableReason {
                        errorMessage = reason
                    }
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    if fileQuery == nil && effectiveThreadQuery == nil {
                        throw error
                    }
                    GoatCoreLog.warning("ComposerMentionSearch secondary desktop-app lookup failed: \(error.localizedDescription)")
                }
            }
            guard current == generation, !Task.isCancelled else { return }
            candidates = combined
        } catch is CancellationError {
            return
        } catch {
            guard current == generation, !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
    }

    func emptyMessage(for trigger: ComposerTrigger) -> String {
        errorMessage ?? composerTriggerEmptyMessage(kind: trigger.kind, isLoading: isLoading, query: trigger.query)
    }
}

/// Mounts `ComposerTriggerMenuView` above the capsule while an `@` trigger is active.
struct ComposerMentionMenu: View {
    @Environment(\.locale) private var locale
    @Bindable var viewModel: ThreadDetailViewModel
    let skillCatalog: ComposerSkillCatalogController
    let cursorUTF16: Int
    let onApply: (_ text: String, _ cursorUTF16: Int) -> Void
    @State private var search: ComposerMentionSearch
    @State private var dismissedStart: Int?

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
        let client = viewModel.client
        let threadID = viewModel.threadID
        let machineID = viewModel.machineID
        let envID = viewModel.resolvedComposerEnvironmentID
        let fetchAppsClosure: (@Sendable () async throws -> ComposerDesktopAppsResult)?
        let fetchCuaClosure: (@Sendable () async -> ComposerComputerUseAvailability)?
        if let catalog = client as? any GoatCoreComposerCatalogProviding {
            fetchAppsClosure = {
                try await catalog.listDesktopAppsForComposer(environmentID: envID, threadID: threadID)
            }
            fetchCuaClosure = {
                await catalog.fetchComputerUseAvailability(environmentID: envID)
            }
        } else {
            fetchAppsClosure = nil
            fetchCuaClosure = nil
        }
        _search = State(initialValue: ComposerMentionSearch(
            search: { query in
                try await client.searchFiles(threadID: threadID, query: query, limit: 20)
            },
            searchThreads: { query in
                let page = try await client.searchThreads(
                    query: ThreadSearchQuery(
                        query: query,
                        machineID: machineID,
                        cursor: nil,
                        limit: 12
                    )
                )
                return page.items
            },
            fetchApps: fetchAppsClosure,
            fetchCuaAvailability: fetchCuaClosure,
            excludingThreadID: threadID
        ))
    }

    private var trigger: ComposerTrigger? {
        ComposerMentionSource.mentionTrigger(text: viewModel.draftText, cursorUTF16: cursorUTF16)
    }

    private var effectiveComputerUnavailableReason: String? {
        if ComposerPlanMode.isEnabled && viewModel.composerConfig.interactionMode == .plan {
            return GoatL10n.isKoreanLocale(locale)
                ? "플랜 모드에서는 컴퓨터 사용이 꺼져 있습니다."
                : "Computer use is off in plan mode."
        }
        return search.computerUnavailableReason
    }

    var body: some View {
        Group {
            if let trigger, trigger.rangeStart != dismissedStart {
                let allCandidates = ComposerMentionSource.capabilityCandidates(
                    computerUnavailableReason: effectiveComputerUnavailableReason
                )
                + skillCatalog.skills.filter(\.isMenuEligible).map { $0.triggerCandidate(locale: locale) }
                + search.candidates
                let rows = ComposerMentionSource.rows(trigger: trigger, candidates: allCandidates)
                ComposerTriggerMenuView(
                    kind: trigger.kind,
                    rows: rows,
                    emptyMessage: search.emptyMessage(for: trigger),
                    errorMessage: rows.isEmpty ? nil : search.errorMessage,
                    onSelect: { row in
                        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.draftText)
                        onApply(applied.text, applied.cursorUTF16)
                    },
                    onDismiss: { dismissedStart = trigger.rangeStart },
                    onRetry: search.canRetry ? { Task { await search.retry() } } : nil
                )
                .task(id: MentionSearchKey(trigger: trigger)) {
                    await search.checkComputerUseAvailabilityIfNeeded()
                    if ComposerMentionSource.shouldLoadSkills(for: trigger) {
                        await skillCatalog.ensureLoaded(for: viewModel)
                    }
                    await search.load(
                        fileQuery: ComposerMentionSource.fileSearchQuery(for: trigger),
                        threadQuery: ComposerMentionSource.threadSearchQuery(for: trigger),
                        fetchApps: ComposerMentionSource.shouldFetchApps(for: trigger)
                    )
                }
            }
        }
        .onChange(of: trigger?.rangeStart) { _, start in
            if start == nil { dismissedStart = nil }
        }
    }
}

private struct MentionSearchKey: Hashable {
    let prefix: String?
    let fileQuery: String?
    let threadQuery: String?
    let fetchApps: Bool
    let loadSkills: Bool

    init(trigger: ComposerTrigger) {
        prefix = parseMentionQuery(trigger.query).prefix?.rawValue
        fileQuery = ComposerMentionSource.fileSearchQuery(for: trigger)
        threadQuery = ComposerMentionSource.threadSearchQuery(for: trigger)
        fetchApps = ComposerMentionSource.shouldFetchApps(for: trigger)
        loadSkills = ComposerMentionSource.shouldLoadSkills(for: trigger)
    }
}
