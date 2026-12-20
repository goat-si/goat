import SwiftUI

/// Composer @ mentions (P5B2-03, RN ThreadComposer.tsx:209,381 + use-composer-command-menu.ts:771-916) through lane
/// 12B's trigger engine and ComposerTriggerMenuView (PR #6538). Native supplies Files & folders from
/// `client.searchFiles`. `capabilityCandidates` provides the RN capability row models/icons once the native
/// composer carries typed `ComposerContextRecord` payloads and host CUA availability; until that seam lands,
/// `ComposerMentionMenu` does not mount unwired capability rows or categories without a native source.
public enum ComposerMentionSource {
    /// 12B's bare-@ categories that have no native source yet.
    public static let unsupportedCategoryIDs: Set<String> = ["category:skill", "category:app", "category:thread"]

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

    /// Rows for an @ trigger with the unsupported categories removed.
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
    /// nothing typed after it, and for any typed unprefixed text; bare `@` shows the categories only
    /// (use-composer-command-menu.ts:575-582, 615-620).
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

/// File search behind the @ menu (RN useComposerPathSearch, state/queries.ts:477-530): results of the newest query,
/// or its error with Retry. An error is shown as the error, never as an empty result.
@MainActor
@Observable
final class ComposerMentionSearch {
    typealias Sleep = @Sendable (Duration) async throws -> Void

    /// RN `COMPOSER_PATH_SEARCH_DEBOUNCE_MS` (`state/queries.ts:108,524`).
    static let debounceDuration: Duration = .milliseconds(200)

    private(set) var candidates: [ComposerTriggerCandidate] = []
    private(set) var isLoading = false
    private(set) var errorMessage: String?
    private var lastQuery: String?
    /// Only the newest load or retry writes results, errors and the loading flag.
    private var generation: UInt64 = 0
    @ObservationIgnored private let debounceDuration: Duration
    @ObservationIgnored private let sleep: Sleep
    @ObservationIgnored private let search: @Sendable (String) async throws -> [FileSearchMatchItem]

    init(
        debounceDuration: Duration = ComposerMentionSearch.debounceDuration,
        sleep: @escaping Sleep = { try await Task.sleep(for: $0) },
        search: @escaping @Sendable (String) async throws -> [FileSearchMatchItem]
    ) {
        self.debounceDuration = debounceDuration
        self.sleep = sleep
        self.search = search
    }

    var canRetry: Bool { errorMessage != nil && lastQuery != nil }

    func load(_ query: String?) async {
        await runLoad(query, debounce: true)
    }

    func retry() async {
        await runLoad(lastQuery, debounce: false)
    }

    private func runLoad(_ query: String?, debounce: Bool) async {
        generation &+= 1
        let current = generation
        lastQuery = query
        // Results of an earlier query are never selectable while the new one loads.
        candidates = []
        errorMessage = nil
        guard let query else {
            isLoading = false
            return
        }
        isLoading = true
        do {
            if debounce, debounceDuration > .zero {
                try await sleep(debounceDuration)
                guard current == generation, !Task.isCancelled else { return }
            }
            let matches = try await search(query)
            guard current == generation else { return }
            isLoading = false
            guard !Task.isCancelled else { return }
            candidates = ComposerMentionSource.fileCandidates(matches)
        } catch is CancellationError {
            if current == generation { isLoading = false }
        } catch {
            guard current == generation else { return }
            isLoading = false
            guard !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
    }

    func emptyMessage(for trigger: ComposerTrigger) -> String {
        errorMessage ?? composerTriggerEmptyMessage(kind: trigger.kind, isLoading: isLoading, query: trigger.query)
    }
}

/// Mounts 12B's ComposerTriggerMenuView above the capsule while an @ trigger is active.
struct ComposerMentionMenu: View {
    @Bindable var viewModel: ThreadDetailViewModel
    let cursorUTF16: Int
    let onApply: (_ text: String, _ cursorUTF16: Int) -> Void
    @State private var search: ComposerMentionSearch
    @State private var dismissedStart: Int?

    init(viewModel: ThreadDetailViewModel, cursorUTF16: Int, onApply: @escaping (_ text: String, _ cursorUTF16: Int) -> Void) {
        self.viewModel = viewModel
        self.cursorUTF16 = cursorUTF16
        self.onApply = onApply
        let client = viewModel.client
        let threadID = viewModel.threadID
        _search = State(initialValue: ComposerMentionSearch { query in
            try await client.searchFiles(threadID: threadID, query: query, limit: 20)
        })
    }

    private var trigger: ComposerTrigger? {
        ComposerMentionSource.mentionTrigger(text: viewModel.draftText, cursorUTF16: cursorUTF16)
    }

    var body: some View {
        Group {
            if let trigger, trigger.rangeStart != dismissedStart {
                // Only mount candidates backed by a live native seam (file search); capability rows wait for
                // typed ComposerContextRecord + host CUA availability wiring so no dead rows ship.
                ComposerTriggerMenuView(
                    kind: trigger.kind,
                    rows: ComposerMentionSource.rows(trigger: trigger, candidates: search.candidates),
                    emptyMessage: search.emptyMessage(for: trigger),
                    errorMessage: search.errorMessage,
                    onSelect: { row in
                        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.draftText)
                        onApply(applied.text, applied.cursorUTF16)
                    },
                    onDismiss: { dismissedStart = trigger.rangeStart },
                    onRetry: search.canRetry ? { Task { await search.retry() } } : nil
                )
                // Keyed on prefix and query, so choosing the Files row (@file:) searches at once.
                .task(id: MentionSearchKey(trigger: trigger)) {
                    await search.load(ComposerMentionSource.fileSearchQuery(for: trigger))
                }
            }
        }
        // A dismissed menu comes back once its trigger ends (deleted or completed).
        .onChange(of: trigger?.rangeStart) { _, start in
            if start == nil { dismissedStart = nil }
        }
    }

}

private struct MentionSearchKey: Hashable {
    let prefix: String?
    let query: String?

    init(trigger: ComposerTrigger) {
        prefix = parseMentionQuery(trigger.query).prefix?.rawValue
        query = ComposerMentionSource.fileSearchQuery(for: trigger)
    }
}
