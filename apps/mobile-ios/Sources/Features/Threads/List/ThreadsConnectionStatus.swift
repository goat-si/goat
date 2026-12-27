import SwiftUI

/// Whether a computer is still sending the thread list after it connected.
protocol ThreadListCatchUpReading: Sendable {
    func isCatchingUp(environmentID: String) -> Bool
}

extension LiveGoatCoreClient: ThreadListCatchUpReading {
    func isCatchingUp(environmentID: String) -> Bool { frames.threadList.isCatchingUp(environmentID) }
}

extension CutoverGatedGoatCoreClient: ThreadListCatchUpReading {
    func isCatchingUp(environmentID: String) -> Bool {
        (readyForwardingTarget as? any ThreadListCatchUpReading)?.isCatchingUp(environmentID: environmentID) ?? false
    }
}

extension DeferredLiveGoatCoreClient: ThreadListCatchUpReading {
    func isCatchingUp(environmentID: String) -> Bool {
        (resolvedClientIfReady() as? any ThreadListCatchUpReading)?.isCatchingUp(environmentID: environmentID) ?? false
    }
}

/// The header's quiet connection line (RN `workspace-connection-status.ts:85-165`).
enum ThreadsConnectionStatus {
    static func subtitle(active: MachineSummary?, isSyncing: Bool, locale: Locale = GoatL10n.activeLocale) -> String? {
        guard let active else { return GoatL10n.sourceText("Not paired", locale: locale) }
        switch active.status {
        // A degraded route still works: RN's pill stays silent while a connection is up.
        case .online, .degraded:
            return isSyncing ? SettingsL10n.pair(en: "Syncing…", ko: "동기화 중…", locale: locale) : nil
        case .connecting:
            let name = active.name.trimmingCharacters(in: .whitespacesAndNewlines)
            return name.isEmpty
                ? SettingsL10n.pair(en: "Reconnecting…", ko: "다시 연결 중…", locale: locale)
                : SettingsL10n.pair(en: "Reconnecting to \(name)", ko: "\(name)에 다시 연결 중", locale: locale)
        case .offline: return GoatL10n.sourceText("\(active.name) · Offline", locale: locale)
        case .authExpired: return GoatL10n.sourceText("\(active.name) · Sign in required", locale: locale)
        }
    }
}

/// Shows "Syncing…" only for a catch-up that outlasts RN's 800 ms, so a fast one never flickers.
@MainActor @Observable
final class ThreadsSyncStatusModel {
    private(set) var isSyncing = false
    @ObservationIgnored var delay: Duration = .milliseconds(800)
    /// A host that never reports the end of its list must not leave the line up.
    @ObservationIgnored var longest: Duration = .seconds(30)
    @ObservationIgnored private var task: Task<Void, Never>?

    func update(catchingUp: Bool) {
        guard catchingUp else {
            task?.cancel()
            task = nil
            if isSyncing { isSyncing = false }
            return
        }
        guard task == nil else { return }
        let (delay, longest) = (delay, longest)
        task = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.isSyncing = true
            try? await Task.sleep(for: longest)
            guard !Task.isCancelled else { return }
            self?.isSyncing = false
        }
    }
}

struct ThreadsSyncStatusObserver: ViewModifier {
    let model: ThreadsSyncStatusModel
    let workspace: WorkspaceViewModel

    func body(content: Content) -> some View {
        content
            .onAppear(perform: refresh)
            .onChange(of: workspace.machines) { refresh() }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in refresh() }
    }

    private func refresh() {
        let reader = workspace.client as? any ThreadListCatchUpReading
        model.update(catchingUp: workspace.machines.contains {
            $0.status.countsAsOnline && reader?.isCatchingUp(environmentID: $0.id) == true
        })
    }
}
