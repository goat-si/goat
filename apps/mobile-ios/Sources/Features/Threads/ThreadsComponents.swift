import SwiftUI

public struct ThreadsFilterBarView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadsViewModel
    public let machines: [MachineSummary]
    public let onQueryChanged: () -> Void

    public init(
        viewModel: ThreadsViewModel,
        machines: [MachineSummary],
        onQueryChanged: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.machines = machines
        self.onQueryChanged = onQueryChanged
    }

    public var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                GoatSearchField("Search threads, projects, or hosts", text: $viewModel.searchQuery)
                Button {
                    viewModel.layoutMode = viewModel.layoutMode == .grouped ? .flat : .grouped
                } label: {
                    Image(systemName: viewModel.layoutMode == .grouped ? "rectangle.3.group" : "list.bullet")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Switch layout: \(viewModel.layoutMode.rawValue)")
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(ThreadsFilterScope.allCases) { scope in
                        GoatFilterChip(
                            scope.rawValue,
                            isSelected: viewModel.filterScope == scope
                        ) {
                            viewModel.filterScope = scope
                            onQueryChanged()
                        }
                    }

                    GoatFilterChip(
                        "Owned only",
                        isSelected: viewModel.ownedAgentsOnly
                    ) {
                        viewModel.ownedAgentsOnly.toggle()
                        onQueryChanged()
                    }

                    if !machines.isEmpty {
                        Menu {
                            Button("All hosts") {
                                viewModel.selectedMachineID = nil
                                onQueryChanged()
                            }
                            ForEach(machines) { machine in
                                Button(machine.name) {
                                    viewModel.selectedMachineID = machine.id
                                    onQueryChanged()
                                }
                            }
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "desktopcomputer")
                                    .font(.system(size: 12, weight: .medium))
                                Text(selectedMachineLabel)
                                    .font(GoatTokens.Typography.pill)
                                Image(systemName: "chevron.down")
                                    .font(.system(size: 10, weight: .semibold))
                            }
                            .foregroundStyle(
                                viewModel.selectedMachineID == nil
                                    ? palette.foreground.color
                                    : palette.primaryForeground.color
                            )
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .background(
                                viewModel.selectedMachineID == nil
                                    ? palette.groupedCard.color
                                    : palette.primary.color
                            )
                            .clipShape(Capsule())
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 10)
    }

    private var selectedMachineLabel: String {
        guard let id = viewModel.selectedMachineID else { return "All hosts" }
        return machines.first(where: { $0.id == id })?.name ?? id
    }
}

public struct ThreadRowCard: View {
    @Environment(\.goatPalette) private var palette
    public let thread: ThreadSummary
    public let onOpen: () -> Void
    public let onTogglePin: () -> Void
    public let onToggleArchive: () -> Void

    public init(
        thread: ThreadSummary,
        onOpen: @escaping () -> Void,
        onTogglePin: @escaping () -> Void,
        onToggleArchive: @escaping () -> Void
    ) {
        self.thread = thread
        self.onOpen = onOpen
        self.onTogglePin = onTogglePin
        self.onToggleArchive = onToggleArchive
    }

    public var body: some View {
        Button(action: onOpen) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Circle()
                        .fill(runStateColor)
                        .frame(width: 8, height: 8)
                    Text(thread.title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    Text(thread.updatedRelativeLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }

                Text(thread.previewText)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)

                HStack(spacing: 8) {
                    Text(thread.projectName)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text("·")
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(thread.machineName)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if thread.isPinned {
                        Image(systemName: "pin.fill")
                            .font(.system(size: 11))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityLabel("Pinned")
                    }
                    if thread.isArchived {
                        Text("Archived")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                    }
                    Spacer()
                    if thread.unreadCount > 0 {
                        Text("\(thread.unreadCount)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.primaryForeground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(palette.primary.color)
                            .clipShape(Capsule())
                    }
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .goatCardStyle(palette)
        }
        .buttonStyle(.plain)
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
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(action: onToggleArchive) {
                Label(
                    thread.isArchived ? "Unarchive" : "Archive",
                    systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox"
                )
            }
        }
    }

    private var runStateColor: Color {
        switch thread.runState {
        case .running:
            return palette.statusOnline.color
        case .needsApproval:
            return palette.attention.color
        case .idle:
            return palette.iconMuted.color
        case .failed:
            return palette.danger.color
        }
    }
}
