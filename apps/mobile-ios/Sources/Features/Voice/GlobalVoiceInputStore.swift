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
    /// Composers on screen per draft, each with its window. Several, because a pushed copy can appear before the old one
    /// disappears and two windows can show the same thread.
    private var visibleComposers: [String: [UUID: UUID?]] = [:]
    @ObservationIgnored private var drafts: [String: VoiceDraftEndpoint] = [:]

    public init() {}

    /// True while a recording is being prepared, captured or transcribed.
    public var isBusy: Bool { session?.voice.blocksSubmission ?? false }

    /// The dictation to show in the edge pill of `hostID`'s window, or nil when there is none or its composer is visible.
    public func floatingSession(hostID: UUID) -> Session? {
        guard let session, session.hostID == hostID,
              !visibleComposers[session.ownerKey, default: [:]].values.contains(hostID),
              session.voice.presentation.statusKind != nil
        else { return nil }
        return session
    }

    /// The dictation of this draft, shown by every composer of the draft, also one that comes back or sits in another window.
    public func voiceInput(for ownerKey: String) -> VoiceInputViewModel? {
        session?.ownerKey == ownerKey ? session?.voice : nil
    }

    public func isBusy(outside ownerKey: String) -> Bool {
        isBusy && session?.ownerKey != ownerKey
    }

    /// Why `voice` may not record now: the app-wide call or another app-wide dictation holds the microphone.
    public static func microphoneBlocker(for voice: VoiceInputViewModel) -> String? {
        if ThreadLiveVoiceSessionStore.shared.isSessionActive { return GoatL10n.sourceText("End the live voice call before dictating.") }
        return shared.microphoneBlocker(for: voice)
    }

    func microphoneBlocker(for voice: VoiceInputViewModel) -> String? {
        guard isBusy, let session, session.voice !== voice else { return nil }
        return GoatL10n.sourceText("Finish dictating into \(session.label) first.")
    }

    // MARK: - Composers

    /// Whether a composer of this draft is on screen.
    func isShown(_ ownerKey: String) -> Bool { visibleComposers[ownerKey]?.isEmpty == false }

    public func composerDidAppear(_ composerID: UUID, ownerKey: String, hostID: UUID?, draft: VoiceDraftEndpoint) {
        visibleComposers[ownerKey, default: [:]].updateValue(hostID, forKey: composerID)
        drafts[ownerKey] = draft
    }

    public func composerDidDisappear(_ composerID: UUID, ownerKey: String) {
        visibleComposers[ownerKey]?.removeValue(forKey: composerID)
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
        guard session?.ownerKey != ownerKey, visibleComposers[ownerKey, default: [:]].isEmpty else { return }
        drafts[ownerKey] = nil
    }
}

/// Registers a composer's draft while its controls can be seen.
struct ComposerDictationPresence: ViewModifier {
    @Environment(\.liveVoiceRootHostID) private var hostID
    let store: GlobalVoiceInputStore
    let composerID: UUID
    let ownerKey: String
    let draft: VoiceDraftEndpoint
    /// False while a question card takes the composer's place; the recording then moves to the edge pill.
    let isShown: Bool
    @State private var isOnScreen = false

    private struct Registration: Equatable {
        let ownerKey: String
        let hostID: UUID?
        let isVisible: Bool
    }

    func body(content: Content) -> some View {
        content
            .onAppear {
                isOnScreen = true
                apply(Registration(ownerKey: ownerKey, hostID: hostID, isVisible: isShown), replacing: nil)
            }
            .onDisappear {
                isOnScreen = false
                store.composerDidDisappear(composerID, ownerKey: ownerKey)
            }
            .onChange(of: Registration(ownerKey: ownerKey, hostID: hostID, isVisible: isShown && isOnScreen)) { previous, next in
                apply(next, replacing: previous)
            }
    }

    private func apply(_ next: Registration, replacing previous: Registration?) {
        if let previous, previous.ownerKey != next.ownerKey {
            // Without a root overlay no pill would show the recording left behind.
            if previous.hostID == nil, store.voiceInput(for: previous.ownerKey) != nil {
                Task { await store.cancel() }
            }
            store.composerDidDisappear(composerID, ownerKey: previous.ownerKey)
        }
        if next.isVisible {
            store.composerDidAppear(composerID, ownerKey: next.ownerKey, hostID: next.hostID, draft: draft)
        } else {
            store.composerDidDisappear(composerID, ownerKey: next.ownerKey)
        }
    }
}
