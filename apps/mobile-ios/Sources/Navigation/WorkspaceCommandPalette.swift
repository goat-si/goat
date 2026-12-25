import Foundation

/// One row of the command palette (RN `commandPaletteItems.ts`).
struct WorkspaceCommandPaletteItem: Identifiable, Equatable {
    enum Kind: Int, Equatable { case action, thread, project }

    enum Action: Equatable {
        case command(GoatKeyboardCommand)
        case navigate(GoatRoute)
        case selectDetail(GoatRoute)
        case openSettings(GoatRoute)
        case settingsTab
        case thread(id: String, machineID: String)
        case copy(String)
    }

    let id: String
    let kind: Kind
    let title: String
    var detail: String?
    let symbol: String
    let action: Action
    /// Listed last among the threads, as the one already open.
    var isOpen = false
    /// The title, then every other text a search may match, folded once.
    let searchFields: [String]

    init(
        id: String, kind: Kind, title: String, detail: String? = nil, symbol: String, keywords: [String] = [],
        action: Action, isOpen: Bool = false
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.detail = detail
        self.symbol = symbol
        self.action = action
        self.isOpen = isOpen
        searchFields = ([title] + [detail].compactMap { $0 } + keywords).map(WorkspaceCommandPalette.fold)
    }
}

enum WorkspaceCommandPalette {
    static let threadLimit = 20
    /// Actions and projects shown beside matching threads (`PALETTE_SECONDARY_LIMIT`).
    static let secondaryLimit = 3
    /// Recent threads listed before anything is typed.
    static let browseThreadLimit = 50

    static func fold(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive, .widthInsensitive], locale: nil)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func nextIndex(_ index: Int, by step: Int, count: Int) -> Int {
        count == 0 ? 0 : (index + step + count) % count
    }

    /// Ranks like RN and Web. A leading ">" searches actions only. `items` come in recency order within a kind.
    static func results(_ items: [WorkspaceCommandPaletteItem], query: String) -> [WorkspaceCommandPaletteItem] {
        let actionsOnly = query.hasPrefix(">")
        let typed = actionsOnly ? String(query.dropFirst()) : query
        let terms = searchTerms(typed)
        let currentTerms = FormerKoreanWords.inCurrentWords(typed).map(searchTerms)
        let candidates = actionsOnly ? items.filter { $0.kind == .action } : items
        guard !terms.isEmpty else {
            let threads = candidates.filter { $0.kind == .thread }.prefix(browseThreadLimit)
            return candidates.filter { $0.kind == .action } + threads
        }
        let groups = [WorkspaceCommandPaletteItem.Kind.action, .thread, .project].compactMap { kind -> (best: Int, items: [WorkspaceCommandPaletteItem])? in
            let ranked = candidates.enumerated().compactMap { index, item -> (item: WorkspaceCommandPaletteItem, score: Int, index: Int)? in
                guard item.kind == kind,
                      let score = Self.score(item, terms: terms) ?? currentTerms.flatMap({ Self.score(item, terms: $0) }) else { return nil }
                return (item, score, index)
            }.sorted {
                if $0.item.isOpen != $1.item.isOpen { return !$0.item.isOpen }
                return $0.score == $1.score ? $0.index < $1.index : $0.score > $1.score
            }
            guard let first = ranked.first else { return nil }
            // The open thread does not decide where its group sits.
            return (first.item.isOpen ? 0 : first.score, ranked.map(\.item))
        }
        let threadsMatch = groups.contains { $0.items.first?.kind == .thread }
        return groups.enumerated()
            .sorted { $0.element.best == $1.element.best ? $0.offset < $1.offset : $0.element.best > $1.element.best }
            .flatMap { _, group -> ArraySlice<WorkspaceCommandPaletteItem> in
                let isThreads = group.items.first?.kind == .thread
                let limit = isThreads ? threadLimit : threadsMatch ? secondaryLimit : group.items.count
                return group.items.prefix(limit)
            }
    }

    private static func searchTerms(_ text: String) -> [String] {
        fold(text).split(whereSeparator: \.isWhitespace).map(String.init)
    }

    /// Every term has to match. A title that starts with a term beats a word start, any part of the title, then other text.
    private static func score(_ item: WorkspaceCommandPaletteItem, terms: [String]) -> Int? {
        var worst = Int.max
        for term in terms {
            var best = 0
            for (index, field) in item.searchFields.enumerated() {
                guard let range = field.range(of: term) else { continue }
                let startsWord = range.lowerBound == field.startIndex || !field[field.index(before: range.lowerBound)].isLetter
                let quality = index > 0 ? 1 : range.lowerBound == field.startIndex ? 4 : startsWord ? 3 : 2
                best = max(best, quality)
            }
            guard best > 0 else { return nil }
            worst = min(worst, best)
        }
        return worst
    }

    // MARK: - Items

    static func text(_ key: String, _ english: String, locale: Locale) -> String {
        GoatL10n.string(forKey: "palette_\(key)", defaultValue: english, locale: locale)
    }

    @MainActor
    static func items(workspace: WorkspaceViewModel, commands: WorkspacePadCommands, locale: Locale) -> [WorkspaceCommandPaletteItem] {
        let threads = listedThreads(workspace.threads)
        return actions(workspace: workspace, commands: commands, threads: threads, locale: locale)
            + projects(threads, navigator: workspace.navigator, locale: locale)
            + threads.map { threadItem($0, active: commands.activeThread, locale: locale) }
    }

    /// Side chats, subagents and archived threads stay out, as in the list. Written in or changed last comes first.
    private static func listedThreads(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        threads.filter { thread in
            !thread.isArchived && thread.botSession != true && !ThreadSummary.isHiddenLineageChild(
                sideChatOfThreadID: thread.sideChatOfThreadID, lineageRelationship: thread.lineageRelationship,
                botWorkKind: thread.botWorkKind
            )
        }.sorted { ($0.lastPromptAt ?? $0.updatedAt ?? .distantPast) > ($1.lastPromptAt ?? $1.updatedAt ?? .distantPast) }
    }

    @MainActor
    private static func actions(
        workspace: WorkspaceViewModel, commands: WorkspacePadCommands, threads: [ThreadSummary], locale: Locale
    ) -> [WorkspaceCommandPaletteItem] {
        let navigator = workspace.navigator
        let enabled = commands.enabled
        var items: [WorkspaceCommandPaletteItem] = []
        func add(_ key: String, _ english: String, symbol: String, keywords: [String], action: WorkspaceCommandPaletteItem.Action?) {
            guard let action else { return }
            items.append(WorkspaceCommandPaletteItem(
                id: "action:\(key)", kind: .action, title: text(key, english, locale: locale), symbol: symbol,
                keywords: [english] + keywords, action: action
            ))
        }
        func command(_ command: GoatKeyboardCommand) -> WorkspaceCommandPaletteItem.Action? {
            enabled.contains(command) ? .command(command) : nil
        }
        func screen(_ route: GoatRoute) -> WorkspaceCommandPaletteItem.Action? { navigator.canOpen(route.name) ? .navigate(route) : nil }
        func settings(_ name: GoatRouteName) -> WorkspaceCommandPaletteItem.Action? {
            guard navigator.canOpen(name), let page = GoatRoute.settingsPageRoute(name) else { return nil }
            return .openSettings(page)
        }
        let active = commands.activeThread
        if let active, let thread = threads.first(where: { $0.id == active.threadId && $0.machineID == active.environmentId }),
           let draft = draftRoute(thread), navigator.registry.canDraw(draft) {
            let project = projectTitle(thread)
            items.append(WorkspaceCommandPaletteItem(
                id: "action:new_thread_in_project", kind: .action,
                title: String(format: text("new_thread_in_project", "New thread in %@", locale: locale), project),
                symbol: "square.and.pencil", keywords: ["New thread in \(project)", "new task", "chat", "create"], action: .selectDetail(draft)
            ))
        }
        add("open_notes", "Open notes", symbol: "note.text", keywords: ["note", "markdown", "hub", "노트", "메모"], action: screen(.notes))
        add("new_thread_in", "New thread in…", symbol: "square.and.pencil", keywords: ["new task", "chat", "create", "project"], action: command(.newTask))
        add("add_project", "Add project", symbol: "folder.badge.plus", keywords: ["folder", "clone", "repository", "git"], action: screen(.addProject))
        add("open_settings", "Open settings", symbol: "gearshape", keywords: ["preferences", "configuration"], action: navigator.canOpen(.settings) ? .settingsTab : nil)
        add("appearance", "Appearance", symbol: "paintbrush", keywords: ["theme", "colors", "dark", "light"], action: settings(.settingsAppearance))
        add("manage_environments", "Manage environments", symbol: "desktopcomputer", keywords: ["connections", "server", "remote"], action: settings(.settingsEnvironments))
        add("scheduled_tasks", "Scheduled tasks", symbol: "calendar.badge.clock", keywords: ["schedule", "automations", "recurring"], action: settings(.settingsScheduledTasks))
        add("usage", "Usage", symbol: "chart.bar.xaxis", keywords: ["limits", "accounts", "quota"], action: settings(.settingsUsage))
        add("archived_threads", "Archived threads", symbol: "archivebox", keywords: ["restore", "history"], action: settings(.settingsArchive))
        add("open_memory", "Open memory", symbol: "book", keywords: ["remember", "forget", "conflict", "sync", "import"], action: settings(.settingsMemory))
        add("copy_thread_id", "Copy thread ID", symbol: "link", keywords: ["thread", "id", "clipboard"], action: active.map { .copy($0.threadId) })
        add("go_to_file", "Go to file", symbol: "doc.text", keywords: ["open", "files", "browse", "search"], action: command(.files))
        add("open_terminal", "Open terminal", symbol: "terminal", keywords: ["shell", "console"], action: command(.terminal))
        add("review_changes", "Review changes", symbol: "arrow.triangle.pull", keywords: ["diff", "git", "pull request"], action: command(.review))
        return items
    }

    /// The projects the threads belong to, the one used last first.
    @MainActor
    private static func projects(_ threads: [ThreadSummary], navigator: GoatNavigator, locale: Locale) -> [WorkspaceCommandPaletteItem] {
        guard navigator.registry.canDraw(.thread(.draft(GoatThreadDraft()))) else { return [] }
        let newThread = GoatL10n.string(.actionNewThread, locale: locale)
        var seen: Set<String> = []
        return threads.compactMap { thread in
            guard let draft = draftRoute(thread), seen.insert("\(thread.machineID)::\(thread.projectID)").inserted else { return nil }
            return WorkspaceCommandPaletteItem(
                id: "project:\(thread.machineID)::\(thread.projectID)", kind: .project, title: projectTitle(thread),
                detail: [newThread, thread.machineName].filter { !$0.isEmpty }.joined(separator: " · "), symbol: "folder",
                keywords: [thread.projectWorkspaceRoot ?? "", "new thread", "project"], action: .selectDetail(draft)
            )
        }
    }

    private static func threadItem(_ thread: ThreadSummary, active: GoatThreadRef?, locale: Locale) -> WorkspaceCommandPaletteItem {
        let title = thread.title.trimmingCharacters(in: .whitespacesAndNewlines)
        return WorkspaceCommandPaletteItem(
            id: "thread:\(thread.machineID)::\(thread.id)", kind: .thread,
            title: title.isEmpty ? text("untitled_thread", "Untitled thread", locale: locale) : title,
            detail: [projectTitle(thread), thread.machineName].filter { !$0.isEmpty }.joined(separator: " · "),
            symbol: "text.bubble", action: .thread(id: thread.id, machineID: thread.machineID),
            isOpen: active?.threadId == thread.id && active?.environmentId == thread.machineID
        )
    }

    private static func projectTitle(_ thread: ThreadSummary) -> String {
        thread.projectTitle.flatMap { $0.isEmpty ? nil : $0 } ?? thread.projectName
    }

    private static func draftRoute(_ thread: ThreadSummary) -> GoatRoute? {
        guard !thread.projectID.isEmpty, !thread.machineID.isEmpty, !projectTitle(thread).isEmpty else { return nil }
        return .thread(.draft(GoatThreadDraft(environmentId: thread.machineID, projectId: thread.projectID, defaultMachine: false)))
    }
}
