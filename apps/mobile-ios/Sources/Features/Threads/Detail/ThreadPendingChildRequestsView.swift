import SwiftUI

enum ThreadChildRequestCopy {
    private static func pick(_ locale: Locale, _ english: String, _ korean: String) -> String {
        ThreadResendCardCopy.isKorean(locale) ? korean : english
    }

    static func approvalFrom(_ title: String, _ locale: Locale) -> String {
        pick(locale, "Approval from \(title)", "\(title)의 승인 요청")
    }
    static func questionFrom(_ title: String, _ locale: Locale) -> String {
        pick(locale, "Question from \(title)", "\(title)의 질문")
    }
    static func open(_ locale: Locale) -> String { pick(locale, "Open worker", "작업 스레드 열기") }
    static func openLabel(_ title: String, _ locale: Locale) -> String {
        pick(locale, "Open worker \(title)", "작업 스레드 \(title) 열기")
    }
}

/// Child approvals and questions above the parent's own request cards.
struct ThreadChildRequestsSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: ThreadDetailViewModel
    let onOpenThread: ((ThreadSummary) -> Void)?
    @State private var model = ThreadChildRequestsModel()
    @State private var collapsedIDs: Set<String> = []

    var body: some View {
        let approvals = model.approvals
        let questions = model.questions
        VStack(spacing: 12) {
            ForEach(approvals) { approval in
                VStack(alignment: .leading, spacing: 6) {
                    header(ThreadChildRequestCopy.approvalFrom(approval.title, locale), child: approval.child)
                    ThreadPendingApprovalCard(
                        approval: approval.card,
                        isResponding: model.busyIDs.contains(approval.id),
                        isClosed: model.closedIDs.contains(approval.id),
                        onRespond: { action in
                            Task { await model.respond(approval, action: action, for: viewModel) }
                        }
                    )
                    failure(approval.id)
                }
                .threadFeedTapExcluded()
            }
            ForEach(questions) { question in
                VStack(alignment: .leading, spacing: 6) {
                    header(ThreadChildRequestCopy.questionFrom(question.title, locale), child: question.child)
                    ThreadPendingQuestionCard(
                        request: question.card,
                        isCollapsed: Binding(
                            get: { collapsedIDs.contains(question.id) },
                            set: { if $0 { collapsedIDs.insert(question.id) } else { collapsedIDs.remove(question.id) } }
                        ),
                        isResponding: model.busyIDs.contains(question.id),
                        drafts: Binding(
                            get: { ThreadUserInputDraft.seeded(question.card.questions, drafts: model.drafts[question.id] ?? [:]) },
                            set: { model.drafts[question.id] = $0 }
                        ),
                        dismissRequests: viewModel.keyboardDismissRequests,
                        feedTapRequests: viewModel.composerBlurRequests,
                        onSubmit: { answers in
                            viewModel.requestKeyboardDismissal()
                            Task { await model.answer(question, answers: answers, for: viewModel) }
                        },
                        onDismiss: { Task { await model.dismiss(question, for: viewModel) } },
                        onCloseKeyboard: { viewModel.requestKeyboardDismissal() }
                    )
                    failure(question.id)
                }
                .threadFeedTapExcluded()
            }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, approvals.isEmpty && questions.isEmpty ? 0 : 12)
        .onAppear(perform: refresh)
        .onChange(of: viewModel.loadTaskKey) { _, _ in refresh() }
        .onChange(of: viewModel.isDetailLoaded) { _, _ in refresh() }
        // A child starting or finishing a wait changes its card.
        .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
            refresh()
        }
        .onReceive(NotificationCenter.default.publisher(for: .goatLiveThreadDidChange).receive(on: DispatchQueue.main)) { note in
            guard note.userInfo?["deltaText"] == nil, let raw = note.userInfo?["rawThreadId"] as? String,
                  model.invalidate(rawThreadID: raw) else { return }
            refresh()
        }
    }

    private func refresh() {
        Task { await model.refresh(for: viewModel) }
    }

    private func header(_ title: String, child: ThreadSummary) -> some View {
        HStack(spacing: 8) {
            Text(title)
                .font(.subheadline.weight(.bold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            Spacer(minLength: 0)
            if let onOpenThread {
                Button { onOpenThread(child) } label: {
                    Text(ThreadChildRequestCopy.open(locale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(ThreadChildRequestCopy.openLabel(child.title, locale))
            }
        }
        .padding(.horizontal, 4)
    }

    @ViewBuilder
    private func failure(_ id: String) -> some View {
        if let error = model.errorsByID[id] {
            Text(error)
                .font(.subheadline)
                .foregroundStyle(palette.danger.color)
                .padding(.horizontal, 4)
        }
    }
}
