import Foundation
import Observation
import SwiftUI

/// Reads and writes one composer's draft for dictation. It holds the thread's view model, never the composer view,
/// so a transcript still reaches the draft after the composer has left the screen.
@MainActor
public struct VoiceDraftEndpoint {
    public let read: @MainActor () -> VoiceDraftSnapshot?
    public let commit: @MainActor (String, Int) -> Void

    public init(
        read: @escaping @MainActor () -> VoiceDraftSnapshot?,
        commit: @escaping @MainActor (String, Int) -> Void
    ) {
        self.read = read
        self.commit = commit
    }
}

/// The one dictation of the app and the composers on screen (RN `VoiceInputProvider.tsx`).
///
/// A recording belongs to the draft that started it (`ownerKey`). While that draft's composer is on screen the
/// composer shows the controls; otherwise `EdgeDictationPillView` does. Like `ThreadLiveVoiceSessionStore.shared`, composers
/// use `shared` only when the root overlay is mounted.
@Observable
@MainActor
public final class GlobalVoiceInputStore {
    public static let shared = GlobalVoiceInputStore()

    public struct Session {
        public let ownerKey: String
        public let label: String
        public let voice: VoiceInputViewModel
        /// The window whose root overlay draws the pill.
        public let hostID: UUID?
    }

    public private(set) var session: Session?
    /// Composers on screen per draft. A set, because a pushed copy can appear before the old one disappears.
    private var visibleComposers: [String: Set<UUID>] = [:]
    @ObservationIgnored private var drafts: [String: VoiceDraftEndpoint] = [:]

    public init() {}

    /// True while a recording is being prepared, captured or transcribed.
    public var isBusy: Bool { session?.voice.blocksSubmission ?? false }

    /// The dictation to show in the edge pill of `hostID`'s window, or nil when there is none or its composer is visible.
    public func floatingSession(hostID: UUID) -> Session? {
        guard let session, session.hostID == hostID,
              visibleComposers[session.ownerKey, default: []].isEmpty,
              session.voice.presentation.statusKind != nil
        else { return nil }
        return session
    }

    /// The running dictation of this draft, so a composer that comes back shows its own recording.
    public func voiceInput(for ownerKey: String) -> VoiceInputViewModel? {
        session?.ownerKey == ownerKey ? session?.voice : nil
    }

    public func isBusy(outside ownerKey: String) -> Bool {
        isBusy && session?.ownerKey != ownerKey
    }

    // MARK: - Composers

    public func composerDidAppear(_ composerID: UUID, ownerKey: String, draft: VoiceDraftEndpoint) {
        visibleComposers[ownerKey, default: []].insert(composerID)
        drafts[ownerKey] = draft
    }

    public func composerDidDisappear(_ composerID: UUID, ownerKey: String) {
        visibleComposers[ownerKey]?.remove(composerID)
        if visibleComposers[ownerKey]?.isEmpty == true { visibleComposers[ownerKey] = nil }
        if let session, session.ownerKey == ownerKey, session.voice.presentation.statusKind == nil {
            self.session = nil
        }
        releaseUnusedDraft(ownerKey)
    }

    // MARK: - Dictation

    public func start(_ voice: VoiceInputViewModel, ownerKey: String, label: String, hostID: UUID? = nil) async {
        guard !isBusy, let draft = drafts[ownerKey] else { return }
        let previousOwner = session?.ownerKey
        session = Session(ownerKey: ownerKey, label: label, voice: voice, hostID: hostID)
        if let previousOwner { releaseUnusedDraft(previousOwner) }
        await voice.start(
            draftSnapshot: draft.read(),
            readDraft: { [weak self] in self?.drafts[ownerKey]?.read() },
            onCommit: { [weak self] text, cursor in self?.commit(text, cursor, ownerKey: ownerKey) }
        )
    }

    /// Stops recording and adds the transcript to the draft that started it, wherever the person is now.
    @discardableResult
    public func finish() async -> String? {
        await session?.voice.stopAndTranscribe()
    }

    /// Cancels the recording, or dismisses the error it ended with.
    public func cancel() async {
        guard let current = session else { return }
        clearSession()
        await current.voice.cancel()
    }

    /// Records again for the same draft after an error.
    public func retry() async {
        guard let current = session, !isBusy else { return }
        await start(current.voice, ownerKey: current.ownerKey, label: current.label, hostID: current.hostID)
    }

    private func commit(_ text: String, _ cursor: Int, ownerKey: String) {
        drafts[ownerKey]?.commit(text, cursor)
        if session?.ownerKey == ownerKey { clearSession() }
    }

    private func clearSession() {
        guard let ownerKey = session?.ownerKey else { return }
        session = nil
        releaseUnusedDraft(ownerKey)
    }

    private func releaseUnusedDraft(_ ownerKey: String) {
        guard session?.ownerKey != ownerKey, visibleComposers[ownerKey, default: []].isEmpty else { return }
        drafts[ownerKey] = nil
    }
}

/// Registers a composer's draft while it is on screen and hands a returning composer its running dictation.
struct ComposerDictationPresence: ViewModifier {
    let store: GlobalVoiceInputStore
    let composerID: UUID
    let ownerKey: String
    let draft: VoiceDraftEndpoint
    /// The dictation to show: the draft's running one, or nil for a fresh one after a thread switch.
    let onAdopt: (VoiceInputViewModel?) -> Void

    func body(content: Content) -> some View {
        content
            .onAppear {
                store.composerDidAppear(composerID, ownerKey: ownerKey, draft: draft)
                if let running = store.voiceInput(for: ownerKey) { onAdopt(running) }
            }
            .onDisappear { store.composerDidDisappear(composerID, ownerKey: ownerKey) }
            .onChange(of: ownerKey) { previous, next in
                // Without a root overlay no pill would show the recording left behind.
                if store.session?.hostID == nil, store.voiceInput(for: previous) != nil {
                    Task { await store.cancel() }
                }
                store.composerDidDisappear(composerID, ownerKey: previous)
                store.composerDidAppear(composerID, ownerKey: next, draft: draft)
                onAdopt(store.voiceInput(for: next))
            }
    }
}
