import Foundation
import Observation
import SwiftUI

/// Feeds the existing thread float from the browser service for a single thread.
@MainActor @Observable
public final class LiveBrowserFloatFeeder {
    public private(set) var model = RemoteBrowserThreadFloatModel()
    private let service: any RemoteBrowserServiceProtocol
    private let threadId: String
    private var input: RemoteBrowserThreadFloatInput
    private var sessionTask: Task<Void, Never>?
    private var tabsTask: Task<Void, Never>?
    private var loadTask: Task<Void, Never>?
    private var frameTasks: [String: Task<Void, Never>] = [:]
    private var lastSequences: [String: Int] = [:]
    private var generation: UInt64?
    private var epoch = 0
    private var started = false

    public init(service: any RemoteBrowserServiceProtocol, threadId: String,
                isFocused: Bool = true, isForeground: Bool = true) {
        self.service = service
        self.threadId = threadId
        input = RemoteBrowserThreadFloatInput(threadKey: threadId)
        input.focused = isFocused
        input.foreground = isForeground
        input.canRead = false
    }

    public func start() {
        guard !started else { return }
        started = true
        let sessions = service.sessionStates()
        sessionTask = Task { [weak self] in
            for await state in sessions {
                guard let self, !Task.isCancelled else { return }
                self.sessionChanged(state)
            }
        }
        let updates = service.tabUpdates(threadId: threadId)
        tabsTask = Task { [weak self] in
            for await tabs in updates {
                guard let self, !Task.isCancelled else { return }
                self.applyTabs(tabs)
            }
        }
        refresh()
    }

    public func stop() {
        started = false
        epoch += 1
        sessionTask?.cancel(); sessionTask = nil
        tabsTask?.cancel(); tabsTask = nil
        loadTask?.cancel(); loadTask = nil
        frameTasks.values.forEach { $0.cancel() }
        frameTasks.removeAll()
        generation = nil
        model = RemoteBrowserThreadFloatModel()
        input.tabs = []; input.frames = [:]; input.unavailable = [:]; input.errors = [:]; lastSequences = [:]
        input.canRead = false; input.canClose = false; input.connected = true; input.ready = false
        input.closing = []; input.closeErrors = [:]
    }

    public func setFocused(_ focused: Bool) { input.focused = focused; applyTabs(input.tabs) }
    public func setForeground(_ foreground: Bool) { input.foreground = foreground; applyTabs(input.tabs) }

    public func release(tabId: String) async {
        do {
            _ = try await service.releaseControl(surface: .browser, threadId: threadId, tabId: tabId)
            input.errors[tabId] = nil
        } catch {
            input.errors[tabId] = (error as? RemoteBrowserServiceError)?.message ?? error.localizedDescription
        }
        update()
    }

    /// Closes the tab on the computer. A refused close keeps the card and says why.
    public func close(tabId: String) async {
        guard input.canClose, !input.closing.contains(tabId) else { return }
        input.closing.insert(tabId)
        input.closeErrors[tabId] = nil
        update()
        do {
            try await service.closeTab(threadId: threadId, tabId: tabId)
            input.closing.remove(tabId)
            applyTabs(input.tabs.filter { $0.id != tabId })
        } catch {
            input.closing.remove(tabId)
            input.closeErrors[tabId] = RemoteBrowserL10n.closeTabFailed(error: error)
            update()
        }
    }

    private func sessionChanged(_ state: RemoteBrowserSessionState) {
        switch state {
        case .disconnected:
            epoch += 1
            loadTask?.cancel()
            cancelFrameStreams()
            input.connected = false
            input.frames = [:]
            update()
        case .connected(let next):
            guard generation != next || !input.connected else { return }
            generation = next
            epoch += 1
            // RN switches every stream to the new session (liveViewCommands.ts:342-360).
            cancelFrameStreams()
            input.connected = true
            input.frames = [:]; input.unavailable = [:]; input.errors = [:]; lastSequences = [:]
            input.canRead = false
            // The float model's disconnected watermark belongs to the previous session.
            model = RemoteBrowserThreadFloatModel()
            update()
            refresh()
        }
    }

    private func cancelFrameStreams() {
        frameTasks.values.forEach { $0.cancel() }
        frameTasks.removeAll()
    }

    private func refresh() {
        loadTask?.cancel()
        let current = epoch
        loadTask = Task { [weak self, service, threadId] in
            do {
                let capabilities = try await service.capabilities()
                let access = try await service.liveAccess(surface: .browser)
                let tabs = try await service.listTabs(threadId: threadId)
                guard let self, !Task.isCancelled, self.started, self.epoch == current else { return }
                self.input.canRead = capabilities.previewFrames && access != .off
                self.input.canClose = capabilities.liveControl && capabilities.canOperate && access == .watchAndControl
                self.input.ready = true
                self.applyTabs(tabs)
            } catch {
                guard let self, !Task.isCancelled, self.started, self.epoch == current else { return }
                self.input.canRead = false
                self.update()
            }
        }
    }

    private func applyTabs(_ tabs: [RemoteBrowserTab]) {
        input.tabs = RemoteBrowserTabs.sorted(RemoteBrowserTabs.shown(tabs))
        let ids = Set(input.tabs.map(\.id))
        input.closeErrors = input.closeErrors.filter { ids.contains($0.key) }
        for id in frameTasks.keys where !ids.contains(id) || !input.canRead || !input.focused || !input.foreground {
            frameTasks.removeValue(forKey: id)?.cancel()
            input.frames[id] = nil; input.unavailable[id] = nil; input.errors[id] = nil
            if !ids.contains(id) { lastSequences[id] = nil }
        }
        if started && input.canRead && input.focused && input.foreground {
            for tab in input.tabs where frameTasks[tab.id] == nil {
                let id = tab.id
                let stream = service.frames(surface: .browser, threadId: threadId, tabId: id)
                frameTasks[id] = Task { [weak self] in
                    for await event in stream {
                        guard let self, !Task.isCancelled else { return }
                        self.apply(event, tabId: id)
                    }
                }
            }
        }
        update()
    }

    private func apply(_ event: RemoteBrowserFrameEvent, tabId: String) {
        guard input.connected, input.canRead else { return }
        switch event {
        case .frame(let frame):
            guard frame.tabId == nil || frame.tabId == tabId else { return }
            guard frame.seq > (lastSequences[tabId] ?? Int.min) else { return }
            lastSequences[tabId] = frame.seq
            input.frames[tabId] = frame
            input.unavailable[tabId] = nil
        case .unavailable(let reason):
            input.frames[tabId] = nil
            input.unavailable[tabId] = RemoteBrowserUnavailableReason(wireReason: reason)
        }
        update()
    }

    private func update() { model.update(input) }
}

/// Mount as the top-trailing overlay of a thread's transcript.
@MainActor
public struct LiveBrowserFloatOverlay: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var feeder: LiveBrowserFloatFeeder
    private let actions: LiveSurfaceActions
    private let isFocused: Bool

    public init(ref: GoatThreadRef, service: any RemoteBrowserServiceProtocol, actions: LiveSurfaceActions,
                isFocused: Bool) {
        _feeder = State(initialValue: LiveBrowserFloatFeeder(service: service, threadId: ref.threadId, isFocused: isFocused))
        self.actions = actions
        self.isFocused = isFocused
    }

    public var body: some View {
        RemoteBrowserThreadFloat(model: feeder.model, onOpen: { tabId in
            actions.openLiveView(sourceThreadId: nil, tabId: tabId)
        }, onRelease: { tabId in
            Task { await feeder.release(tabId: tabId) }
        }, onClose: { tabId in
            Task { await feeder.close(tabId: tabId) }
        })
        // Opening a thumbnail is not a tap on the feed, which would drop the composer's keyboard.
        .threadFeedTapExcluded()
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
        .onAppear { feeder.setForeground(scenePhase == .active); feeder.start() }
        .onDisappear { feeder.stop() }
        .onChange(of: scenePhase) { _, phase in feeder.setForeground(phase == .active) }
        .onChange(of: isFocused) { _, value in feeder.setFocused(value) }
    }
}
