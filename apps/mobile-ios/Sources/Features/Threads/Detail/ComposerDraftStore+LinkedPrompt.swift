import Foundation
import Observation
import SwiftUI

/// What the thread screen says about a link's prompt, per composer draft (RN prompt-link-actions.ts).
@MainActor
@Observable
final class ThreadLinkedPromptNotices {
    enum Notice: Equatable {
        /// The prompt is in the composer.
        case added(hiddenCharacters: Int)
        /// A draft was already there, so the person chooses.
        case replaces(LinkedPrompt)
        case refused(String)
    }

    static let shared = ThreadLinkedPromptNotices()
    private(set) var byDraftKey: [String: Notice] = [:]

    func show(_ notice: Notice, for key: String) { byDraftKey[key] = notice }
    func clear(_ key: String) { byDraftKey[key] = nil }
}

extension ComposerDraftStore {
    /// Puts a thread link's prompt into the draft of `key` when that draft has no text, and says so. Text the person
    /// already typed stays until they choose Replace. An open composer picks the prompt up through the same
    /// notification the stored drafts arrive by.
    @discardableResult
    func applyLinkedPrompt(
        _ prompt: Result<LinkedPrompt, PromptLinkError>, for key: String,
        notices: ThreadLinkedPromptNotices? = nil
    ) -> Task<Void, Never> {
        Task { @MainActor in
            let notices = notices ?? .shared
            let linked: LinkedPrompt
            switch prompt {
            case .success(let value): linked = value
            case .failure(let error):
                notices.show(.refused(error.message), for: key)
                return
            }
            // `flush` queues behind the first read of the drafts file, so off the main thread it returns only once a
            // draft typed in an earlier launch is visible here.
            await Task.detached(priority: .userInitiated) { self.flush() }.value
            let held = self.draft(for: key)
            let text = held?.text ?? ""
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                self.setDraft(linked.text, attachments: held?.attachmentItems ?? [], for: key, pruneUnlisted: false)
                self.postDraftChange(for: key, hydrated: true)
            } else if text != linked.text {
                notices.show(.replaces(linked), for: key)
                return
            }
            notices.show(.added(hiddenCharacters: linked.hiddenCharacters), for: key)
        }
    }
}

/// The notice above the composer of a thread opened from a link with a prompt.
struct ThreadLinkedPromptNoticeView: View {
    @Environment(\.locale) private var locale
    let key: String
    let isKorean: Bool
    let replace: @MainActor (LinkedPrompt) -> Void
    let notices: ThreadLinkedPromptNotices

    init(key: String, isKorean: Bool, notices: ThreadLinkedPromptNotices = .shared, replace: @escaping @MainActor (LinkedPrompt) -> Void) {
        self.key = key
        self.isKorean = isKorean
        self.notices = notices
        self.replace = replace
    }

    init(viewModel: ThreadDetailViewModel, isKorean: Bool, notices: ThreadLinkedPromptNotices = .shared) {
        self.init(key: viewModel.draftKey, isKorean: isKorean, notices: notices) {
            Self.replaceDraft(of: viewModel, with: $0, notices: notices)
        }
    }

    private var effectiveLocale: Locale {
        isKorean ? Locale(identifier: "ko") : GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        switch notices.byDraftKey[key] {
        case .added(let hidden):
            ThreadTurnNoticeCard(
                symbol: "link", title: GoatL10n.sourceText("Prompt from a link", locale: effectiveLocale),
                detail: Self.warning(hiddenCharacters: hidden, locale: effectiveLocale), actions: [dismiss(key)]
            )
        case .replaces(let prompt):
            ThreadTurnNoticeCard(
                symbol: "link", title: GoatL10n.sourceText("Linked prompt ready. Replace draft?", locale: effectiveLocale),
                detail: Self.warning(hiddenCharacters: prompt.hiddenCharacters, locale: effectiveLocale),
                actions: [
                    .init(title: GoatL10n.sourceTextInContext("linked-prompt", "Keep mine", locale: effectiveLocale)) { notices.clear(key) },
                    .init(title: GoatL10n.sourceText("Replace", locale: effectiveLocale)) { replace(prompt) },
                ]
            )
        case .refused(let message):
            ThreadTurnNoticeCard(
                title: GoatL10n.sourceText("Could not open link", locale: effectiveLocale), detail: message, isError: true,
                actions: [dismiss(key)]
            )
        case nil:
            EmptyView()
        }
    }

    private func dismiss(_ key: String) -> ThreadTurnNoticeCard.Action {
        .init(title: GoatL10n.sourceText("Dismiss", locale: effectiveLocale)) { notices.clear(key) }
    }

    @MainActor
    static func replaceDraft(of viewModel: ThreadDetailViewModel, with prompt: LinkedPrompt, notices: ThreadLinkedPromptNotices) {
        viewModel.draftText = prompt.text
        notices.show(.added(hiddenCharacters: prompt.hiddenCharacters), for: viewModel.draftKey)
    }

    nonisolated static func warning(hiddenCharacters: Int, isKorean: Bool) -> String {
        warning(hiddenCharacters: hiddenCharacters, locale: Locale(identifier: isKorean ? "ko" : "en"))
    }

    nonisolated static func warning(hiddenCharacters: Int, locale: Locale) -> String {
        guard hiddenCharacters > 0 else {
            return GoatL10n.sourceText("This prompt came from a link. Read it before you send.", locale: locale)
        }
        return GoatL10n.sourceText("This prompt had hidden characters, it may be malicious. They were removed. Read it before you send.", locale: locale)
    }
}
