import Foundation
import Observation
import SwiftUI

/// ViewModel managing archived threads and permanent archived-thread deletion owned inside Library.
@Observable
@MainActor
public final class LibraryArchivedThreadsModel {
    public let machineID: String
    public private(set) var threads: [ThreadSummary] = []
    public var pendingDelete: ThreadSummary?
    public private(set) var isDeleting = false
    public private(set) var errorMessage: String?
    private let client: any GoatLibraryClientProtocol
    private var loadGeneration: UInt64 = 0

    public init(client: any GoatLibraryClientProtocol, machineID: String) {
        self.client = client
        self.machineID = machineID
    }

    public func load() async {
        loadGeneration &+= 1
        let generation = loadGeneration
        let loaded = await client.loadArchivedThreads(machineID: machineID)
        guard generation == loadGeneration, !Task.isCancelled else { return }
        threads = loaded
    }

    public func requestDelete(_ thread: ThreadSummary) {
        errorMessage = nil
        pendingDelete = thread
    }

    public func cancelDelete() {
        pendingDelete = nil
    }

    /// Takes the thread the dialog named: the dialog clears `pendingDelete` before its button's task runs.
    public func confirmDelete(_ target: ThreadSummary, connected: Bool) async {
        guard !isDeleting else { return }
        guard connected else {
            errorMessage = GoatL10n.sourceText("Connect to this machine to delete archived threads.")
            pendingDelete = nil
            return
        }
        isDeleting = true
        errorMessage = nil
        defer { isDeleting = false }
        do {
            try await client.deleteArchivedThread(machineID: machineID, threadID: target.id)
            threads.removeAll { $0.id == target.id }
            pendingDelete = nil
        } catch {
            errorMessage = GoatCoreError.sanitizeErrorText(error.localizedDescription, fallback: GoatL10n.sourceText("Could not delete archived thread."))
            pendingDelete = nil
        }
    }

    public func dismissError() {
        errorMessage = nil
    }
}

/// Library-owned collapsible Archived Threads section with confirmed permanent delete support.
struct LibraryArchivedThreadsSectionView: View {
    @Environment(\.goatPalette) private var palette
    @State private var model: LibraryArchivedThreadsModel
    @State private var isExpanded = false
    let machine: MachineSummary
    let connected: Bool

    init(machine: MachineSummary, client: any GoatLibraryClientProtocol, connected: Bool) {
        _model = State(initialValue: LibraryArchivedThreadsModel(client: client, machineID: machine.id))
        self.machine = machine
        self.connected = connected
    }

    var body: some View {
        Group {
            if !model.threads.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Button {
                        withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "archivebox")
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                            Text(GoatL10n.sourceText("Archived threads (\(model.threads.count))"))
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .textCase(.uppercase)
                                .monospacedDigit()
                            Spacer(minLength: 0)
                            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("library-archived-threads-toggle")

                    if isExpanded {
                        VStack(spacing: 0) {
                            ForEach(model.threads) { thread in
                                HStack(spacing: 12) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(thread.title)
                                            .font(.body.weight(.medium))
                                            .foregroundStyle(palette.foreground.color)
                                            .lineLimit(1)
                                        Text(thread.projectName)
                                            .font(.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .lineLimit(1)
                                    }
                                    Spacer(minLength: 8)
                                    Button(role: .destructive) {
                                        model.requestDelete(thread)
                                    } label: {
                                        Image(systemName: "trash")
                                            .font(.system(size: 15, weight: .medium))
                                            .foregroundStyle(connected ? palette.danger.color : palette.iconMuted.color)
                                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                                            .contentShape(Rectangle())
                                    }
                                    .buttonStyle(.plain)
                                    .disabled(!connected || model.isDeleting)
                                    .accessibilityLabel(GoatL10n.sourceText("Delete archived thread \(thread.title)"))
                                }
                                .padding(.vertical, 6)
                                Rectangle()
                                    .fill(palette.border.color)
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                            }
                        }
                    }
                }
                .padding(.top, 8)
                .confirmationDialog(
                    GoatL10n.sourceText("Delete archived thread?"),
                    isPresented: Binding(
                        get: { model.pendingDelete != nil },
                        set: { if !$0 { model.cancelDelete() } }
                    ),
                    titleVisibility: .visible
                ) {
                    if let target = model.pendingDelete {
                        Button(GoatL10n.sourceText("Delete “\(target.title)”"), role: .destructive) {
                            Task { await model.confirmDelete(target, connected: connected) }
                        }
                        Button(GoatL10n.sourceText("Cancel"), role: .cancel) { model.cancelDelete() }
                    }
                } message: {
                    Text(GoatL10n.sourceText("This permanently deletes the archived thread from \(machine.name)."))
                }
                .alert(
                    GoatL10n.sourceText("Could not delete thread"),
                    isPresented: Binding(
                        get: { model.errorMessage != nil },
                        set: { if !$0 { model.dismissError() } }
                    )
                ) {
                    Button(GoatL10n.sourceText("OK"), role: .cancel) { model.dismissError() }
                } message: {
                    Text(model.errorMessage ?? "")
                }
            }
        }
        .task(id: "\(machine.id):\(connected)") {
            await model.load()
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                .receive(on: DispatchQueue.main)
        ) { _ in
            guard connected else { return }
            Task { await model.load() }
        }
    }
}
