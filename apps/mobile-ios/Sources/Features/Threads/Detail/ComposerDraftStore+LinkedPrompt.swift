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

    var body: some View {
        switch notices.byDraftKey[key] {
        case .added(let hidden):
            ThreadTurnNoticeCard(
                symbol: "link", title: isKorean ? "링크에서 온 메시지" : "Prompt from a link",
                detail: Self.warning(hiddenCharacters: hidden, isKorean: isKorean), actions: [dismiss(key)]
            )
        case .replaces(let prompt):
            ThreadTurnNoticeCard(
                symbol: "link", title: isKorean ? "링크의 메시지가 있습니다. 초안을 바꿀까요?" : "Linked prompt ready. Replace draft?",
                detail: Self.warning(hiddenCharacters: prompt.hiddenCharacters, isKorean: isKorean),
                actions: [
                    .init(title: isKorean ? "내 초안 유지" : "Keep mine") { notices.clear(key) },
                    .init(title: isKorean ? "바꾸기" : "Replace") { replace(prompt) },
                ]
            )
        case .refused(let message):
            ThreadTurnNoticeCard(
                title: isKorean ? "링크를 열 수 없습니다" : "Could not open link", detail: message, isError: true,
                actions: [dismiss(key)]
            )
        case nil:
            EmptyView()
        }
    }

    private func dismiss(_ key: String) -> ThreadTurnNoticeCard.Action {
        .init(title: isKorean ? "닫기" : "Dismiss") { notices.clear(key) }
    }

    @MainActor
    static func replaceDraft(of viewModel: ThreadDetailViewModel, with prompt: LinkedPrompt, notices: ThreadLinkedPromptNotices) {
        viewModel.draftText = prompt.text
        notices.show(.added(hiddenCharacters: prompt.hiddenCharacters), for: viewModel.draftKey)
    }

    nonisolated static func warning(hiddenCharacters: Int, isKorean: Bool) -> String {
        guard hiddenCharacters > 0 else {
            return isKorean ? "이 메시지는 링크에서 왔습니다. 보내기 전에 읽어 보세요." : "This prompt came from a link. Read it before you send."
        }
        return isKorean
            ? "이 메시지에 숨은 문자가 있었습니다. 악의적일 수 있어 제거했습니다. 보내기 전에 읽어 보세요."
            : "This prompt had hidden characters, it may be malicious. They were removed. Read it before you send."
    }
}
