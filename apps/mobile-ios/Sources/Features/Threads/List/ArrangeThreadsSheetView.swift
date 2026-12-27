import Observation
import SwiftUI

/// State of Arrange threads: which pinned order to draw while the host catches up, and the moves themselves.
@Observable
@MainActor
final class ArrangeThreadsModel {
    /// The order the person made, drawn until the host reports a change of its own.
    private(set) var pendingOrder: [String]?
    /// Keys this sheet wrote that the host may not have reported yet, so a second drag plans from them.
    private(set) var writtenKeys: [String: String] = [:]
    private(set) var isBusy = false
    /// The state of every listed thread. The tab reads it only for the rows its filters show.
    private(set) var lifecycle: ThreadListLifecycleSnapshot?
    @ObservationIgnored private var isLoadingLifecycle = false
    @ObservationIgnored private var needsLifecycle = false
    var errorMessage: String?

    /// The pinned threads of every machine in one list, as the thread list orders them. Threads relayed from another
    /// machine stay out (RN `ThreadArrangementSheet.tsx:198`); snoozed and settled ones are placed by their shelf.
    func pinned(threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, now: Date) -> [ThreadSummary] {
        let live = Self.arrangeable(threads, lifecycle: lifecycle, now: now).filter(\.isPinned)
        guard let pendingOrder, Set(pendingOrder) == Set(live.map(\.id)) else { return live }
        let byID = Dictionary(live.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return pendingOrder.compactMap { byID[$0] }
    }

    /// Reads the threads' state. Requests that arrive during a read end in one more read, so the newest answer stays.
    func loadLifecycle(threads: @MainActor () -> [ThreadSummary], client: any GoatCoreClientProtocol, fallback: ThreadListLifecycleSnapshot) async {
        guard let list = ThreadListClientResolver.resolve(client) else { return lifecycle = fallback }
        needsLifecycle = true
        guard !isLoadingLifecycle else { return }
        isLoadingLifecycle = true
        defer { isLoadingLifecycle = false }
        while needsLifecycle {
            needsLifecycle = false
            do {
                let snapshot = try await list.loadThreadListLifecycle(threadIDs: threads().map(\.id))
                if lifecycle != snapshot { lifecycle = snapshot }
            } catch {
                if lifecycle == nil { lifecycle = fallback }
            }
        }
    }

    /// Pinned rows drawn from the last launch, whose computer has sent nothing yet. They have no key, so nothing can be
    /// placed against them.
    static func cachedPins(_ threads: [ThreadSummary], client: any GoatCoreClientProtocol) -> Set<String> {
        guard let routing = client as? any ThreadListRoutingClient else { return [] }
        return Set(threads.filter { $0.isPinned && routing.groupRoute(threadID: $0.id) == nil }.map(\.id))
    }

    static func canMove(_ thread: ThreadSummary, lifecycle: ThreadListLifecycleSnapshot) -> Bool {
        lifecycle.calls.contains(.move) && lifecycle.capabilities(forMachine: thread.machineID).contains(.pinReorder)
            && lifecycle.lifecycle(for: thread.id).canOperate
    }

    /// Threads that can be pinned into the order.
    static func unpinned(threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, now: Date) -> [ThreadSummary] {
        arrangeable(threads, lifecycle: lifecycle, now: now).filter { thread in
            !thread.isPinned && thread.isTopLevelRoot && lifecycle.lifecycle(for: thread.id).canOperate
                && lifecycle.capabilities(forMachine: thread.machineID).contains(.pinning)
        }
    }

    private static func arrangeable(_ threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, now: Date) -> [ThreadSummary] {
        threads.filter { thread in
            let life = lifecycle.lifecycle(for: thread.id)
            let snoozed = life.snoozedUntil.map { $0 > now } ?? false
            return !life.isRemote && !thread.isArchived && !thread.isHiddenLineageChild && thread.botSession != true && !snoozed && !life.settled
        }
    }

    func move(_ shown: [ThreadSummary], from source: IndexSet, to destination: Int,
              client: any GoatCoreClientProtocol, refresh: @MainActor () async -> Void) async {
        guard !isBusy, source.count == 1, let from = source.first, shown.indices.contains(from) else { return }
        var order = shown.map(\.id)
        let moved = order[from]
        order.move(fromOffsets: source, toOffset: destination)
        guard order != shown.map(\.id) else { return }
        isBusy = true
        defer { isBusy = false }
        pendingOrder = order
        do {
            guard let arranger = client as? any ThreadArrangementClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "arrangePinnedThread")
            }
            let written = try await arranger.arrangePinnedThread(threadID: moved, orderedThreadIDs: order, knownKeys: writtenKeys)
            writtenKeys.merge(written) { _, last in last }
        } catch {
            pendingOrder = nil
            writtenKeys = [:]
            errorMessage = GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain)
        }
        await refresh()
    }

    func setPinned(_ thread: ThreadSummary, _ isPinned: Bool, client: any GoatCoreClientProtocol,
                   refresh: @MainActor () async -> Void) async {
        guard !isBusy else { return }
        isBusy = true
        defer { isBusy = false }
        do {
            _ = try await client.setThreadPinned(threadID: thread.id, isPinned: isPinned)
            pendingOrder = nil
            writtenKeys = [:]
            await refresh()
        } catch {
            errorMessage = GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain)
        }
    }

    /// The host reported a new order. While a move is being sent it may be a half-written one.
    func hostOrderChanged() {
        guard !isBusy else { return }
        pendingOrder = nil
        writtenKeys = [:]
    }
}

/// RN `ThreadArrangementSheet`: drag the pinned threads into order, pin and unpin.
struct ArrangeThreadsSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let refresh: @MainActor () async -> Void
    let onClose: () -> Void
    @State var model = ArrangeThreadsModel()

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let threads = workspace.threads
        let lifecycle = model.lifecycle ?? .empty
        let cachedIDs = ArrangeThreadsModel.cachedPins(threads, client: workspace.client)
        let pinned = model.lifecycle == nil ? [] : model.pinned(threads: threads.filter { !cachedIDs.contains($0.id) }, lifecycle: lifecycle, now: viewModel.now())
        let cached = threads.filter { cachedIDs.contains($0.id) && !$0.isArchived && !$0.isHiddenLineageChild && $0.botSession != true }
        let showsMachine = Set(threads.map(\.machineID)).count > 1
        let others = model.lifecycle == nil ? [] : ArrangeThreadsModel.unpinned(threads: threads, lifecycle: lifecycle, now: viewModel.now())
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: ThreadOrganizeCopy.text("Arrange threads", "스레드 정렬", language),
                subtitle: ThreadOrganizeCopy.text("Drag pinned threads into order", "고정된 스레드를 끌어 순서를 바꾸세요", language),
                closeLabel: ThreadOrganizeCopy.text("Close arrange threads", "스레드 정렬 닫기", language), onClose: onClose
            )
            List {
                Section(header: header(ThreadOrganizeCopy.text("Pinned", "고정됨", language))) {
                    if pinned.isEmpty && cached.isEmpty && model.lifecycle != nil {
                        Text(ThreadOrganizeCopy.text("Pin a thread to arrange it here.", "스레드를 고정하면 여기에서 정렬할 수 있습니다.", language))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
                            .listRowBackground(Color.clear)
                    }
                    ForEach(pinned) { thread in
                        pinnedRow(thread, in: pinned, showsMachine: showsMachine, language)
                            .moveDisabled(model.isBusy || !ArrangeThreadsModel.canMove(thread, lifecycle: lifecycle))
                    }
                    .onMove { source, destination in move(pinned, from: source, to: destination) }
                    ForEach(cached) { row($0, pinned: true, showsMachine: showsMachine, language).moveDisabled(true) }
                }
                if !others.isEmpty {
                    Section(header: header(ThreadOrganizeCopy.text("Not pinned", "고정 안 됨", language))) {
                        ForEach(others) { thread in
                            row(thread, pinned: false, showsMachine: showsMachine, language)
                        }
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            #if os(iOS)
            .environment(\.editMode, .constant(.active))
            #endif
        }
        .background(RNWorkspaceSurfaces.listCanvas(for: palette).color.ignoresSafeArea())
        .onChange(of: threads, initial: true) { _, _ in loadLifecycle() }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)
        ) { _ in
            // Settling or snoozing on another device changes no listed thread.
            loadLifecycle()
        }
        .onChange(of: threads.filter(\.isPinned).map(\.id)) { _, _ in model.hostOrderChanged() }
        .alert(ThreadOrganizeCopy.text("Could not arrange threads", "스레드를 정렬할 수 없습니다", language), isPresented: Binding(
            get: { model.errorMessage != nil }, set: { if !$0 { model.errorMessage = nil } }
        )) {
            Button(ThreadOrganizeCopy.text("OK", "확인", language), role: .cancel) {}
        } message: {
            Text(model.errorMessage ?? "")
        }
        .presentationDetents([.large])
    }

    private func header(_ title: String) -> some View {
        Text(title).font(.footnote.weight(.semibold)).foregroundStyle(palette.foregroundMuted.color).textCase(nil)
    }

    private func move(_ shown: [ThreadSummary], from source: IndexSet, to destination: Int) {
        Task { await model.move(shown, from: source, to: destination, client: workspace.client, refresh: refresh) }
    }

    private func loadLifecycle() {
        Task { await model.loadLifecycle(threads: { workspace.threads }, client: workspace.client, fallback: viewModel.lifecycle) }
    }

    @ViewBuilder
    private func pinnedRow(_ thread: ThreadSummary, in shown: [ThreadSummary], showsMachine: Bool, _ language: Locale) -> some View {
        let index = shown.firstIndex { $0.id == thread.id } ?? 0
        let canMove = ArrangeThreadsModel.canMove(thread, lifecycle: model.lifecycle ?? .empty)
        row(thread, pinned: true, showsMachine: showsMachine, language)
            .accessibilityActions {
                if canMove && index > 0 {
                    Button(ThreadOrganizeCopy.text("Move up", "위로 이동", language)) {
                        move(shown, from: IndexSet(integer: index), to: index - 1)
                    }
                }
                if canMove && index + 1 < shown.count {
                    Button(ThreadOrganizeCopy.text("Move down", "아래로 이동", language)) {
                        move(shown, from: IndexSet(integer: index), to: index + 2)
                    }
                }
            }
    }

    private func row(_ thread: ThreadSummary, pinned: Bool, showsMachine: Bool, _ language: Locale) -> some View {
        let detail = [thread.projectName, showsMachine ? thread.machineName : ""].filter { !$0.isEmpty }.joined(separator: " · ")
        return HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(GoatThreadTitle.display(thread.title)).font(.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                if !detail.isEmpty {
                    Text(detail).font(.footnote).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                Task { await model.setPinned(thread, !pinned, client: workspace.client, refresh: refresh) }
            } label: {
                Image(systemName: pinned ? "pin.slash" : "pin")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model.isBusy)
            .accessibilityLabel(pinned
                ? ThreadOrganizeCopy.text("Unpin \(GoatThreadTitle.display(thread.title))", "\(GoatThreadTitle.display(thread.title)) 고정 해제", language)
                : ThreadOrganizeCopy.text("Pin \(GoatThreadTitle.display(thread.title))", "\(GoatThreadTitle.display(thread.title)) 고정", language))
        }
        .padding(.vertical, 4)
        .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
        .listRowBackground(Color.clear)
    }
}
