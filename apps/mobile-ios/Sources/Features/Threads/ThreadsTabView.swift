import Foundation
import Observation
import SwiftUI

public enum ThreadsFilterScope: String, CaseIterable, Identifiable, Sendable {
    case all = "All"
    case active = "Running"
    case pinned = "Pinned"

    public var id: String { rawValue }
}

/// Thin presentation ViewModel for the Threads tab (filtering + project grouping over Rust-backed snapshots).
@Observable
@MainActor
public final class ThreadsViewModel {
    public var searchQuery: String = ""
    public var filterScope: ThreadsFilterScope = .all

    public init() {}

    public func filteredThreads(from threads: [ThreadSummary]) -> [ThreadSummary] {
        let scoped = threads.filter { thread in
            switch filterScope {
            case .all:
                return true
            case .active:
                return thread.runState == .running || thread.runState == .needsApproval
            case .pinned:
                return thread.isPinned
            }
        }
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return scoped }
        return scoped.filter {
            $0.title.localizedCaseInsensitiveContains(trimmed)
                || $0.projectName.localizedCaseInsensitiveContains(trimmed)
                || $0.previewText.localizedCaseInsensitiveContains(trimmed)
        }
    }

    public func groupedByProject(from threads: [ThreadSummary]) -> [(project: String, items: [ThreadSummary])] {
        let filtered = filteredThreads(from: threads)
        var order: [String] = []
        var map: [String: [ThreadSummary]] = [:]
        for item in filtered {
            if map[item.projectName] == nil {
                order.append(item.projectName)
            }
            map[item.projectName, default: []].append(item)
        }
        return order.map { ($0, map[$0] ?? []) }
    }
}

public struct ThreadsTabView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = ThreadsViewModel()

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "square.and.pencil",
                trailingAccessibilityLabel: "New thread or pair machine",
                onAccountTap: { workspace.isMachinePickerPresented = true },
                onTrailingTap: { workspace.presentPairing() }
            ) {
                WorkspaceMachinePill(machine: workspace.snapshot?.activeMachine) {
                    workspace.isMachinePickerPresented = true
                }
            }

            filterBar(palette: palette)
            Divider().overlay(palette.border.color)

            content(palette: palette)
        }
        .background(palette.screen.color)
    }

    private func filterBar(palette: GoatColorPalette) -> some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                TextField("Search threads", text: $viewModel.searchQuery)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .textFieldStyle(.plain)
                if !viewModel.searchQuery.isEmpty {
                    Button {
                        viewModel.searchQuery = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(palette.iconMuted.color)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )

            HStack(spacing: 8) {
                ForEach(ThreadsFilterScope.allCases) { scope in
                    let isSelected = viewModel.filterScope == scope
                    Button {
                        viewModel.filterScope = scope
                    } label: {
                        Text(scope.rawValue)
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(
                                isSelected ? palette.primaryForeground.color : palette.foreground.color
                            )
                            .padding(.horizontal, 14)
                            .padding(.vertical, 7)
                            .background(
                                isSelected ? palette.primary.color : palette.groupedCard.color
                            )
                            .clipShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .frame(minHeight: 36)
                }
                Spacer()
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 10)
    }

    @ViewBuilder
    private func content(palette: GoatColorPalette) -> some View {
        switch workspace.loadState {
        case .idle, .loading:
            VStack(spacing: 12) {
                ProgressView().tint(palette.primary.color)
                Text("Loading threads")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message):
            VStack(spacing: 12) {
                Image(systemName: "bolt.slash")
                    .font(.system(size: 26, weight: .medium))
                    .foregroundStyle(palette.warning.color)
                Text("Threads unavailable")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 300)
                Button("Retry") {
                    Task { await workspace.refresh() }
                }
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.primaryForeground.color)
                .padding(.horizontal, 18)
                .padding(.vertical, 10)
                .background(palette.primary.color)
                .clipShape(Capsule())
                .goatMinTouchTarget()
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .loaded(let snapshot):
            let groups = viewModel.groupedByProject(from: snapshot.threads)
            if groups.isEmpty {
                VStack(spacing: 10) {
                    Image(systemName: "text.alignleft")
                        .font(.system(size: 26, weight: .regular))
                        .foregroundStyle(palette.iconMuted.color)
                    Text("No matching threads")
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("Clear filters or pair a host to view active conversations.")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                }
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 16) {
                        ForEach(groups, id: \.project) { group in
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text(group.project)
                                        .font(GoatTokens.Typography.sectionTitle)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    Spacer()
                                    Text("\(group.items.count)")
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .goatTabularDigits()
                                }
                                .padding(.horizontal, 4)

                                ForEach(group.items) { thread in
                                    threadRow(thread, palette: palette)
                                }
                            }
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await workspace.refresh()
                }
            }
        }
    }

    private func threadRow(_ thread: ThreadSummary, palette: GoatColorPalette) -> some View {
        Button {
            workspace.openThread(id: thread.id)
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Circle()
                        .fill(runStateColor(thread.runState, palette: palette))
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
                    Text(thread.machineName)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if thread.isPinned {
                        Image(systemName: "pin.fill")
                            .font(.system(size: 11))
                            .foregroundStyle(palette.iconMuted.color)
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
    }

    private func runStateColor(_ state: ThreadRunState, palette: GoatColorPalette) -> Color {
        switch state {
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
