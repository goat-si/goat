import SwiftUI

/// Opaque bottom sheet for managing browser tabs (`INV-06`, `PHIL-01`, `PHIL-04`):
/// - Positional tab titles (`Rule 6`) with clear owner badges (`에이전트 탭` vs `내 컴퓨터 탭`).
/// - Per-tab close (`×` + swipe-to-close) for agent tabs with confirmation.
/// - Clear disabled explainer (`내 컴퓨터 탭은 PC에서 닫기`) for personal PC tabs (never silently vanished).
/// - Sticky `+ 새 탭 열기` and `에이전트 탭 모두 닫기 (N)` actions.
struct RemoteBrowserTabsSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: RemoteBrowserViewModel

    @State private var pendingCloseTabId: String?
    @State private var confirmsCloseAll = false

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: RemoteBrowserL10n.Key) -> String { RemoteBrowserL10n.string(key, locale: language) }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                #if !os(iOS)
                HStack(spacing: 8) {
                    Text(t(.tabs))
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 0)
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.down")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(RemoteBrowserL10n.collapseViewLabel(locale: language))
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 6)
                .background(palette.sheet.color)
                #endif
                List {
                if viewModel.tabs.isEmpty {
                    Text(t(.noTabs))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.sheet.color)
                        .listRowSeparator(.hidden)
                } else {
                    Section {
                        ForEach(Array(viewModel.tabs.enumerated()), id: \.element.id) { index, tab in
                            tabRow(tab, index: index)
                        }
                    }
                    .listRowBackground(palette.sheet.color)
                }

                Section {
                    if viewModel.canOpenPage {
                        Button {
                            dismiss()
                            viewModel.requestNewTab()
                        } label: {
                            Label(t(.newTab), systemImage: "plus")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowSeparator(.hidden)
                        .accessibilityIdentifier("remote-browser-sheet-new-tab")
                    }
                    let agentCount = viewModel.agentTabs.count
                    if agentCount >= 2 && viewModel.capabilities.canOperate && viewModel.capabilities.liveControl && viewModel.liveAccess == .watchAndControl {
                        Button(role: .destructive) {
                            confirmsCloseAll = true
                        } label: {
                            Label(
                                RemoteBrowserL10n.closeAllAgentTabsLabel(agentCount, locale: language),
                                systemImage: "xmark.square"
                            )
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.danger.color)
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(viewModel.isClosingTab)
                        .listRowSeparator(.hidden)
                        .accessibilityIdentifier("remote-browser-sheet-close-all")
                    }
                }
                .listRowBackground(palette.sheet.color)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(palette.sheet.color)
            }
            .navigationTitle(t(.tabs))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.down")
                            .font(.body.weight(.semibold))
                    }
                    .tint(palette.foreground.color)
                    .accessibilityLabel(RemoteBrowserL10n.collapseViewLabel(locale: language))
                }
            }
        }
        .presentationDetents([.medium, .large])
        .confirmationDialog(
            RemoteBrowserL10n.closeTabConfirmTitle(locale: language),
            isPresented: Binding(get: { pendingCloseTabId != nil }, set: { if !$0 { pendingCloseTabId = nil } }),
            titleVisibility: .visible
        ) {
            Button(t(.closeTab), role: .destructive) {
                if let tabId = pendingCloseTabId {
                    pendingCloseTabId = nil
                    Task {
                        let closed = await viewModel.closeTab(tabId)
                        if closed, viewModel.tabs.isEmpty {
                            viewModel.closedLastTab = true
                            dismiss()
                        }
                    }
                }
            }
            .disabled(viewModel.isClosingTab)
        } message: {
            Text(RemoteBrowserL10n.closeTabConfirmMessage(machineName: viewModel.remoteMachineName, locale: language))
        }
        .confirmationDialog(
            RemoteBrowserL10n.closeAllAgentTabsConfirmTitle(viewModel.agentTabs.count, locale: language),
            isPresented: $confirmsCloseAll,
            titleVisibility: .visible
        ) {
            Button(RemoteBrowserL10n.closeAllAgentTabsLabel(viewModel.agentTabs.count, locale: language), role: .destructive) {
                Task {
                    _ = await viewModel.closeAllAgentTabs()
                    if viewModel.tabs.isEmpty { dismiss() }
                }
            }
            .disabled(viewModel.isClosingTab)
        } message: {
            Text(RemoteBrowserL10n.closeAllAgentTabsConfirmMessage(machineName: viewModel.remoteMachineName, locale: language))
        }
    }

    @ViewBuilder
    private func tabRow(_ tab: RemoteBrowserTab, index: Int) -> some View {
        let isSelected = tab.id == viewModel.activeTabId
        let closability = viewModel.closability(for: tab.id)
        HStack(spacing: 12) {
            Button {
                viewModel.selectTab(tab.id)
                dismiss()
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: tab.owner == .person ? "desktopcomputer" : "globe")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(isSelected ? palette.foreground.color : palette.iconMuted.color)
                        .frame(width: 22)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(viewModel.tabLabel(at: index, locale: language))
                            .font(.system(size: 15, weight: isSelected ? .semibold : .regular))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(ownerSubtitle(for: tab.owner))
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                    Spacer(minLength: 4)
                    if isSelected {
                        Image(systemName: "checkmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .accessibilityHidden(true)
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if closability.isClosable {
                Button {
                    pendingCloseTabId = tab.id
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(viewModel.isClosingTab)
                .accessibilityLabel(RemoteBrowserL10n.closeNamedTabLabel(viewModel.tabLabel(at: index, locale: language), locale: language))
                .accessibilityIdentifier("remote-browser-sheet-close-\(tab.id)")
            }
        }
        .listRowBackground(palette.sheet.color)
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if closability.isClosable {
                Button(role: .destructive) {
                    pendingCloseTabId = tab.id
                } label: {
                    Label(t(.closeTab), systemImage: "xmark.square")
                }
                .disabled(viewModel.isClosingTab)
            }
        }
    }

    private func ownerSubtitle(for owner: RemoteBrowserTabOwner) -> String {
        switch owner {
        case .agent:
            return RemoteBrowserL10n.agentTabBadge(locale: language)
        case .person:
            return RemoteBrowserL10n.personalPcTabExplainer(locale: language)
        case .unknown:
            return RemoteBrowserL10n.unknownTabBadge(locale: language)
        }
    }
}
