import SwiftUI

/// The board of one thread group. It reads the live threads, so a member's state changes while the board is open.
struct ThreadGroupBoardSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let group: ThreadGroupRecord
    let threads: [ThreadSummary]
    let refresh: @MainActor () async -> Void
    let onClose: () -> Void
    @State private var stopTarget: ThreadGroupBoard.Member?

    private var store: ThreadGroupsStore { viewModel.threadGroups }
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func text(_ english: GoatL10nSourceText, _ korean: String) -> String { ThreadOrganizeCopy.text(english, korean, language) }

    var body: some View {
        let current = store.groupsByEnvironment[group.environmentID]?.first { $0.groupID == group.groupID }
        let routing = workspace.client as? any ThreadListRoutingClient
        let board = current.map { current in
            ThreadGroupBoard(
                group: current, threads: workspace.threads + threads,
                usage: { routing?.contextUsage(threadID: $0.id) },
                isRelayed: { routing?.groupRoute(threadID: $0.id)?.nodeID != nil },
                hasActiveRun: { routing?.hasActiveRun(threadID: $0.id) ?? false }
            )
        }
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: (current ?? group).displayTitle(locale: language), subtitle: board?.summary(language), subtitleLineLimit: 3,
                closeLabel: GoatL10n.string(.actionClose, locale: language), onClose: onClose
            )
            List {
                if let board, !board.machines.isEmpty {
                    ForEach(board.machines) { machine in
                        Section {
                            ForEach(machine.members) { row($0) }
                        } header: {
                            Text(machine.name)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
                        }
                    }
                } else {
                    Text(board == nil ? text("This thread group was deleted.", "이 스레드 그룹은 삭제되었습니다.")
                        : text("No threads in this group yet.", "이 그룹에는 아직 스레드가 없습니다."))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
        }
        .background(RNWorkspaceSurfaces.listCanvas(for: palette).color.ignoresSafeArea())
        .presentationDetents([.medium, .large])
        .confirmationDialog(
            stopTarget.map(stopLabel) ?? "", isPresented: Binding(get: { stopTarget != nil }, set: { if !$0 { stopTarget = nil } }),
            titleVisibility: .visible, presenting: stopTarget
        ) { member in
            Button(stopLabel(member), role: .destructive) {
                Task { await store.stopBoardMember(member, client: workspace.client, refresh: refresh) }
            }
            Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) {}
        } message: { member in
            let title = member.thread.map { GoatThreadTitle.display($0.title) } ?? member.record.threadID
            Text(member.isRelayed
                ? text("Stop “\(title)” on its machine?", "“\(title)”을(를) 해당 기기에서 중지할까요?")
                : text("Force stop “\(title)”? Its run ends now and the agent process is closed.",
                       "“\(title)”을(를) 강제 중지할까요? 실행이 바로 끝나고 에이전트 프로세스가 종료됩니다."))
        }
        .alert(text("Thread group", "스레드 그룹"), isPresented: Binding(
            get: { store.boardMessage != nil }, set: { if !$0 { store.boardMessage = nil } }
        )) {
            Button(text("OK", "확인"), role: .cancel) {}
        } message: {
            Text(store.boardMessage ?? "")
        }
    }

    private func stopLabel(_ member: ThreadGroupBoard.Member) -> String {
        member.isRelayed ? text("Stop", "중지") : text("Force stop", "강제 중지")
    }

    private func role(_ member: ThreadGroupBoard.Member) -> String {
        switch member.record.role {
        case .parent: text("Lead", "리드")
        case .child: text("Worker", "워커")
        case .member, .unknown: text("Member", "멤버")
        }
    }

    private func detail(_ member: ThreadGroupBoard.Member) -> String {
        var parts = [role(member), member.status.label(language)]
        if let usage = member.usage {
            parts.append(ThreadGroupBoard.tokens(usage.usedTokens, language))
            if let amount = usage.costAmount {
                parts.append(ThreadGroupBoard.cost(amount, currency: usage.costCurrency ?? "USD", language))
            }
        }
        return parts.joined(separator: " · ")
    }

    private func row(_ member: ThreadGroupBoard.Member) -> some View {
        HStack(spacing: 8) {
            Button {
                guard let thread = member.thread else { return }
                onClose()
                viewModel.openThread(thread, in: workspace)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(member.thread.map { GoatThreadTitle.display($0.title) } ?? member.record.threadID)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(detail(member))
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(member.status == .needsYou ? palette.warning.color : palette.foregroundMuted.color)
                        .lineLimit(2)
                }
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(member.thread == nil)
            if member.canStop, let thread = member.thread {
                let isStopping = store.stoppingThreadIDs.contains(thread.id)
                Button { stopTarget = member } label: {
                    Text(isStopping ? text("Stopping…", "중지 중…") : stopLabel(member))
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.danger.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(isStopping)
                .accessibilityLabel("\(stopLabel(member)), \(GoatThreadTitle.display(thread.title))")
            }
        }
        .padding(.trailing, 10)
        .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
        .listRowBackground(Color.clear)
    }
}
