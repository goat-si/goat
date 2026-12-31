import Foundation
import Observation

/// What is typed in the field of the dock. The words stay in the dock until the screen it opens takes them, so nothing is lost when the
/// person comes back from the list of projects or the chat does not load.
@MainActor
@Observable
final class WorkspaceDockDraft {
    struct Message: Equatable {
        let tab: WorkspaceTab
        let text: String
        /// False only fills the composer of the screen, where files and the model are chosen.
        let sends: Bool
    }

    static let shared = WorkspaceDockDraft()
    /// How long a screen that is still loading may take before the message waits there for the person.
    static let sendLimit: Duration = .seconds(10)
    private static let defaultsKey = "workspace-dock-drafts"

    private(set) var pending: Message?
    /// When a message stops being sent by itself, counted from the moment the person pressed Send.
    private(set) var deadline = ContinuousClock.now
    /// The keyboard is up for the field of the dock and not for a field of the tab.
    var isFocused = false
    private var texts: [String: String] {
        didSet { defaults.set(texts, forKey: Self.defaultsKey) }
    }
    @ObservationIgnored private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        texts = defaults.dictionary(forKey: Self.defaultsKey) as? [String: String] ?? [:]
    }

    subscript(tab: WorkspaceTab) -> String {
        get { texts[tab.rawValue] ?? "" }
        set { texts[tab.rawValue] = newValue.isEmpty ? nil : newValue }
    }

    func hand(_ tab: WorkspaceTab, sends: Bool, at pressed: ContinuousClock.Instant = .now) {
        let text = self[tab].trimmingCharacters(in: .whitespacesAndNewlines)
        pending = text.isEmpty ? nil : Message(tab: tab, text: text, sends: sends)
        deadline = pressed + Self.sendLimit
    }

    func take(for tab: WorkspaceTab) -> Message? {
        guard let message = pending, message.tab == tab else { return nil }
        pending = nil
        self[tab] = ""
        return message
    }

    /// The person is back at the tabs and no screen took the message.
    func keep() { pending = nil }

    /// True once [ready] holds. False when the screen went away, it took too long, or the person changed the words or anything else that
    /// goes with them: then they send it themselves.
    static func waits<Message: Equatable>(
        until ready: () -> Bool, before deadline: ContinuousClock.Instant, unchanged message: () -> Message
    ) async -> Bool {
        let handed = message()
        while !ready() {
            guard message() == handed, ContinuousClock.now < deadline, (try? await Task.sleep(for: .milliseconds(50))) != nil else { return false }
        }
        return message() == handed && ContinuousClock.now < deadline
    }
}

extension NewTaskDraftViewModel {
    /// The first message of a thread typed in the dock.
    func takeDockMessage(from dock: WorkspaceDockDraft = .shared) async {
        // Without a stored draft nothing would keep the words.
        guard record != nil, let message = dock.take(for: .threads) else { return }
        guard text.isEmpty, draftAttachments.isEmpty else {
            text = [text, message.text].filter { !$0.isEmpty }.joined(separator: "\n")
            return
        }
        text = message.text
        // The person may have looked for the project a while, so the limit starts with this screen.
        let deadline = ContinuousClock.now + WorkspaceDockDraft.sendLimit
        guard message.sends, await WorkspaceDockDraft.waits(until: { canSend }, before: deadline, unchanged: { chosenByPerson }) else { return }
        await send()
    }

    /// The draft without what the app fills in while it loads: the default model and the project's branch and workspace.
    private var chosenByPerson: NewTaskDraftRecord? {
        guard var draft = record else { return nil }
        draft.revision = 0
        draft.updatedAt = .distantPast
        // The store ends this as soon as the person picks a branch or a workspace.
        if draft.workspaceFollowsProject == true { draft.workspace = NewTaskWorkspaceSelection() }
        return draft
    }
}

extension GoatBotFullViewModel {
    /// A message to GOAT typed in the dock. It is only sent by itself when nothing else waits in this chat: words left here before would go
    /// with it, and with an open approval it could read as the answer. It is for the chat that opens first. The words stay in the dock while
    /// no chat can keep them as its draft, and when another chat opens before that one is loaded.
    func takeDockMessage(from dock: WorkspaceDockDraft = .shared) async {
        // The dock opens GOAT without naming it. A page that names a bot or a computer was opened from somewhere else, maybe above that one.
        guard requestedBotID == nil, requestedMachineID == nil else { return }
        let picks = chatPicks
        var destination: String?
        while dock.pending?.tab == .bots {
            destination = destination ?? draftKey
            guard chatPicks == picks, draftKey == nil || draftKey == destination else { return dock.keep() }
            // A queued message that is being edited is not a draft either.
            if isChatSettled, draftKey != nil, draftStore != nil, queuedEdit == nil { break }
            // After the limit the words only fill the composer, so there is no hurry.
            let pause: Duration = ContinuousClock.now < dock.deadline ? .milliseconds(50) : .seconds(1)
            guard (try? await Task.sleep(for: pause)) != nil else { return }
        }
        let deadline = dock.deadline
        guard let message = dock.take(for: .bots) else { return }
        guard !hasDraft, composerQuote == nil, addressedBotTarget == nil else {
            composerText = [composerText, message.text].filter { !$0.isEmpty }.joined(separator: "\n")
            return
        }
        composerText = message.text
        guard message.sends, await WorkspaceDockDraft.waits(until: { canSubmit }, before: deadline, unchanged: {
            [composerText, draftKey, "\(chatPicks)", addressedBotTarget.map { "\($0)" }, composerQuote.map { "\($0)" }, "\(attachmentSlotsInUse)",
             (activeModelState ?? bot?.modelState).map { "\($0.providerID ?? "") \($0.configuration)" }]
        }), approvals.isEmpty else { return }
        sendWithComposerTriggers()
    }
}
