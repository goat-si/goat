import SwiftUI

/// Exact 1:1 RN single-row `ThreadListFilters` strip (compact machine menu + project menu + sleek filter menu + optional reset).
/// Obeys `PHIL-04` (invariant silhouette across host counts) and `PHIL-05` (unified monochrome `Menu` grammar).
public struct ThreadsFilterBarView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadsViewModel
    public let machines: [MachineSummary]
    public let projects: [String]
    public let needsYouCount: Int
    public let onQueryChanged: () -> Void

    public init(
        viewModel: ThreadsViewModel,
        machines: [MachineSummary],
        projects: [String] = [],
        needsYouCount: Int = 0,
        onQueryChanged: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.machines = machines
        self.projects = projects
        self.needsYouCount = needsYouCount
        self.onQueryChanged = onQueryChanged
    }

    public var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                hostFilterMenu
                projectFilterMenu
                viewOptionsMenu

                if viewModel.hasActiveFilters {
                    Button {
                        viewModel.clearAllFilters()
                        onQueryChanged()
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.system(size: 18))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(
                                width: GoatTokens.Layout.minTouchTarget,
                                height: GoatTokens.Layout.minTouchTarget
                            )
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Reset thread filters")
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 2)
            .padding(.bottom, 8)
        }
    }

    private var onlineMachineCount: Int {
        machines.filter { $0.status == .online }.count
    }

    private var machineStatusColor: Color {
        guard !machines.isEmpty else { return palette.iconMuted.color }
        if needsYouCount > 0 { return palette.attention.color }
        return onlineMachineCount > 0 ? palette.statusOnline.color : palette.iconMuted.color
    }

    private var hostChipLabel: String {
        guard !machines.isEmpty else { return "Pair machine" }
        let baseName: String
        if let id = viewModel.selectedMachineID {
            baseName = machines.first(where: { $0.id == id })?.name ?? id
        } else {
            baseName = "All machines"
        }
        return "\(baseName) · \(onlineMachineCount)/\(machines.count)"
    }

    private var hostFilterMenu: some View {
        let isHostSelectionAvailable = machines.count > 1
        let isActive = viewModel.selectedMachineID != nil
        return Menu {
            Button {
                viewModel.selectedMachineID = nil
                onQueryChanged()
            } label: {
                if viewModel.selectedMachineID == nil {
                    Label("All machines", systemImage: "checkmark")
                } else {
                    Text("All machines")
                }
            }
            ForEach(machines) { machine in
                Button {
                    viewModel.selectedMachineID = machine.id
                    onQueryChanged()
                } label: {
                    if viewModel.selectedMachineID == machine.id {
                        Label(machine.name, systemImage: "checkmark")
                    } else {
                        Text(machine.name)
                    }
                }
            }
        } label: {
            RNCompactChip(
                label: hostChipLabel,
                isSelected: isActive,
                trailingSymbol: "chevron.down",
                isDisabled: !isHostSelectionAvailable
            ) {
                HStack(spacing: 6) {
                    Circle()
                        .fill(machineStatusColor)
                        .frame(width: 8, height: 8)
                        .accessibilityHidden(true)
                    Image(systemName: viewModel.selectedMachineID == nil && machines.count > 1 ? "server.rack" : "laptopcomputer")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(isActive ? palette.primaryForeground.color : palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
            }
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .disabled(!isHostSelectionAvailable)
        .accessibilityLabel("Host filter")
        .accessibilityValue(hostChipLabel)
        .accessibilityHint(isHostSelectionAvailable ? "Choose a machine to filter threads" : "Pair another machine to filter by host")
    }

    private var projectFilterMenu: some View {
        let isActive = viewModel.selectedProjectName != nil
        let label = viewModel.selectedProjectName ?? "All projects"
        let hasProjects = !projects.isEmpty
        return Menu {
            Button {
                viewModel.selectedProjectName = nil
                onQueryChanged()
            } label: {
                if viewModel.selectedProjectName == nil {
                    Label("All projects", systemImage: "checkmark")
                } else {
                    Text("All projects")
                }
            }
            ForEach(projects, id: \.self) { project in
                Button {
                    viewModel.selectedProjectName = project
                    onQueryChanged()
                } label: {
                    if viewModel.selectedProjectName == project {
                        Label(project, systemImage: "checkmark")
                    } else {
                        Text(project)
                    }
                }
            }
        } label: {
            RNCompactChip(
                label: label,
                isSelected: isActive,
                trailingSymbol: "chevron.down",
                isDisabled: !hasProjects
            )
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .disabled(!hasProjects)
        .accessibilityLabel("Project filter")
        .accessibilityValue(label)
    }

    private var viewOptionsMenu: some View {
        let isCustomized = viewModel.filterScope != .all || viewModel.ownedAgentsOnly || viewModel.layoutMode == .flat
        let label: String = {
            if viewModel.filterScope != .all {
                return viewModel.filterScope.rawValue
            }
            if viewModel.ownedAgentsOnly {
                return "Owned only"
            }
            return viewModel.layoutMode == .flat ? "Flat" : "Filter"
        }()

        return Menu {
            Section("Status") {
                ForEach(ThreadsFilterScope.allCases) { scope in
                    Button {
                        viewModel.filterScope = scope
                        onQueryChanged()
                    } label: {
                        if viewModel.filterScope == scope {
                            Label(scope.rawValue, systemImage: "checkmark")
                        } else {
                            Text(scope.rawValue)
                        }
                    }
                }
            }

            Section("Layout") {
                ForEach(ThreadsLayoutMode.allCases) { mode in
                    Button {
                        viewModel.layoutMode = mode
                    } label: {
                        if viewModel.layoutMode == mode {
                            Label(mode.rawValue, systemImage: "checkmark")
                        } else {
                            Text(mode.rawValue)
                        }
                    }
                }
            }

            Section("Agents") {
                Button {
                    viewModel.ownedAgentsOnly.toggle()
                    onQueryChanged()
                } label: {
                    if viewModel.ownedAgentsOnly {
                        Label("Owned only", systemImage: "checkmark")
                    } else {
                        Text("Owned only")
                    }
                }
            }
        } label: {
            RNCompactChip(
                label: label,
                isSelected: isCustomized,
                trailingSymbol: "chevron.down"
            ) {
                Image(systemName: "line.3.horizontal.decrease")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(isCustomized ? palette.primaryForeground.color : palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .accessibilityLabel("Thread view options")
        .accessibilityValue(label)
    }
}

/// Exact RN `ThreadListV2Section` compact label + horizontal 1px hairline rule.
struct ThreadListSectionHeader: View {
    @Environment(\.goatPalette) private var palette
    let label: String

    var body: some View {
        HStack(spacing: 10) {
            Text(label)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Rectangle()
                .fill(palette.border.color)
                .frame(height: 1)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 14)
        .padding(.bottom, 6)
        .background(palette.screen.color)
    }
}

/// Exact 1:1 RN `ThreadListV2Row` — sleek flat borderless row directly on `screen` canvas with thin inset hairline.
public struct ThreadRowCard: View {
    @Environment(\.goatPalette) private var palette
    public let thread: ThreadSummary
    public let showTrailingDivider: Bool
    public let isSearching: Bool
    public let onOpen: () -> Void
    public let onTogglePin: () -> Void
    public let onToggleArchive: () -> Void

    public init(
        thread: ThreadSummary,
        showTrailingDivider: Bool = true,
        isSearching: Bool = false,
        onOpen: @escaping () -> Void,
        onTogglePin: @escaping () -> Void,
        onToggleArchive: @escaping () -> Void
    ) {
        self.thread = thread
        self.showTrailingDivider = showTrailingDivider
        self.isSearching = isSearching
        self.onOpen = onOpen
        self.onTogglePin = onTogglePin
        self.onToggleArchive = onToggleArchive
    }

    public var body: some View {
        let statusPresentation = ThreadRowStatusPresentation.presentation(for: thread.runState)
        let isUnread = thread.unreadCount > 0 && !thread.isArchived

        Button(action: onOpen) {
            VStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 4) {
                    // Line 1: compact provider glyph + 16pt title + mutually exclusive status/time
                    HStack(alignment: .center, spacing: 8) {
                        leadingMark

                        Text(thread.title)
                            .font(.system(
                                size: 16,
                                weight: isUnread ? .semibold : (thread.isArchived ? .regular : .medium)
                            ))
                            .foregroundStyle(
                                thread.isArchived ? palette.foregroundMuted.color : palette.foreground.color
                            )
                            .lineLimit(1)

                        Spacer(minLength: 8)

                        HStack(spacing: 6) {
                            if thread.isPinned {
                                Image(systemName: "pin")
                                    .font(.system(size: 11, weight: .medium))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .accessibilityLabel("Pinned")
                            }

                            if let statusPresentation {
                                HStack(spacing: 4) {
                                    Text(statusPresentation.label)
                                        .font(.system(size: 13, weight: .bold))
                                        .foregroundStyle(statusColor(for: statusPresentation.tone))
                                        .lineLimit(1)
                                    Image(systemName: statusSymbol(for: thread.runState))
                                        .font(.system(size: 12, weight: .semibold))
                                        .foregroundStyle(statusColor(for: statusPresentation.tone))
                                        .accessibilityHidden(true)
                                }
                            } else {
                                Text(thread.updatedRelativeLabel)
                                    .font(.system(size: 13, weight: .regular))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                    .lineLimit(1)
                            }
                        }
                        .fixedSize(horizontal: true, vertical: false)
                    }

                    // Line 2: concise origin metadata (`project · machine`) — no noisy 2-line preview at rest
                    HStack(spacing: 6) {
                        Text(originLine)
                            .font(.system(size: 13, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .padding(.leading, 22)

                    if isSearching && !thread.previewText.isEmpty {
                        Text(thread.previewText)
                            .font(.system(size: 13, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .padding(.leading, 22)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 11)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)

                if showTrailingDivider {
                    Rectangle()
                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                        .frame(height: 1)
                        .padding(.leading, GoatTokens.Layout.screenHorizontalPadding)
                }
            }
            .background(palette.screen.color)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(rowAccessibilityLabel(status: statusPresentation))
        .accessibilityAction(named: thread.isPinned ? "Unpin thread" : "Pin thread", onTogglePin)
        .accessibilityAction(named: thread.isArchived ? "Unarchive thread" : "Archive thread", onToggleArchive)
        .contextMenu {
            Button(
                thread.isPinned ? "Unpin thread" : "Pin thread",
                systemImage: thread.isPinned ? "pin.slash" : "pin",
                action: onTogglePin
            )
            Button(
                thread.isArchived ? "Unarchive thread" : "Archive thread",
                systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox",
                action: onToggleArchive
            )
        }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            Button(action: onTogglePin) {
                Label(thread.isPinned ? "Unpin" : "Pin", systemImage: thread.isPinned ? "pin.slash" : "pin")
            }
            .tint(palette.primary.color)
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(action: onToggleArchive) {
                Label(
                    thread.isArchived ? "Unarchive" : "Archive",
                    systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox"
                )
            }
            .tint(palette.foregroundMuted.color)
        }
    }

    @ViewBuilder
    private var leadingMark: some View {
        if thread.isOwnedAgent {
            GoatBotGlyphView(size: 14, inkColor: palette.iconMuted.color, eyeColor: palette.screen.color)
        } else {
            Image(systemName: "person.2")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 14, height: 14)
                .accessibilityHidden(true)
        }
    }

    private var originLine: String {
        var parts = [thread.projectName, thread.machineName]
        if thread.isArchived {
            parts.append("Archived")
        }
        return parts.joined(separator: " · ")
    }

    private func statusSymbol(for runState: ThreadRunState) -> String {
        switch runState {
        case .running:
            return "circle.dotted"
        case .needsApproval:
            return "exclamationmark.circle"
        case .failed:
            return "exclamationmark.triangle"
        case .idle:
            return "circle"
        }
    }

    private func statusColor(for tone: ThreadRowStatusPresentation.Tone) -> Color {
        switch tone {
        case .neutral:
            return thread.runState == .failed ? palette.foregroundMuted.color : palette.foreground.color
        case .attention:
            return palette.attention.color
        }
    }

    private func rowAccessibilityLabel(status: ThreadRowStatusPresentation?) -> String {
        var parts = [thread.title, thread.projectName, thread.machineName]
        if let status {
            parts.append(status.label)
        }
        if thread.isPinned {
            parts.append("Pinned")
        }
        if thread.isArchived {
            parts.append("Archived")
        }
        if thread.unreadCount > 0 {
            parts.append("\(thread.unreadCount) unread")
        }
        parts.append(thread.updatedRelativeLabel)
        return parts.joined(separator: ", ")
    }
}

/// New thread compose sheet wired to the Muse Dock `"New thread"` pill & Threads compose flow.
public struct NewThreadComposeSheetView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    public let availableBots: [BotRosterItem]
    @Bindable public var viewModel: ThreadsViewModel
    public let onSubmit: () -> Void

    public init(
        availableBots: [BotRosterItem],
        viewModel: ThreadsViewModel,
        onSubmit: @escaping () -> Void
    ) {
        self.availableBots = availableBots
        self.viewModel = viewModel
        self.onSubmit = onSubmit
    }

    private var selectedBot: BotRosterItem? {
        availableBots.first(where: { $0.id == viewModel.composeBotID }) ?? availableBots.first
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 10) {
                        GoatBotGlyphView(size: 26, inkColor: palette.icon.color, eyeColor: palette.screen.color)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(selectedBot?.name ?? "New thread")
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                            if let selectedBot {
                                Text("\(selectedBot.machineName) · \(selectedBot.defaultModelLabel)")
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        Spacer()
                        if availableBots.count > 1 {
                            Menu {
                                ForEach(availableBots) { bot in
                                    Button {
                                        viewModel.composeBotID = bot.id
                                    } label: {
                                        if bot.id == selectedBot?.id {
                                            Label(bot.name, systemImage: "checkmark")
                                        } else {
                                            Text("\(bot.name) (\(bot.machineName))")
                                        }
                                    }
                                }
                            } label: {
                                HStack(spacing: 4) {
                                    Text("Bot")
                                        .font(GoatTokens.Typography.pill)
                                    Image(systemName: "chevron.down")
                                        .font(.system(size: 10, weight: .semibold))
                                }
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 8)
                                .background(palette.groupedCard.color)
                                .clipShape(Capsule())
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            }
                            .accessibilityLabel("Choose bot")
                            .accessibilityValue(selectedBot?.name ?? "None")
                        }
                    }

                    TextField("What should we work on?", text: $viewModel.composePromptText, axis: .vertical)
                        .lineLimit(3...8)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .textFieldStyle(.plain)
                        .padding(14)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .accessibilityLabel("New thread prompt")

                    if case .failed(let message) = viewModel.composeState {
                        Text(message)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    GoatPrimaryButton(
                        viewModel.composeState == .launching ? "Starting…" : "Start thread",
                        systemImage: "arrow.up",
                        isFullWidth: true,
                        isDisabled: viewModel.composeState == .launching
                    ) {
                        onSubmit()
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("New Thread")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }
}
