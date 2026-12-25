import SwiftUI

/// Where the pull request is in the merge queue, and the way in or out. Hidden when there is no queue to join.
struct PullRequestMergeQueueRow: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: PullRequestDetailViewModel
    let locale: Locale

    static func stateLabel(_ raw: String, locale: Locale) -> String {
        switch raw.lowercased() {
        case "queued": ForgeText.queueQueued.string(locale)
        case "awaiting_checks": ForgeText.queueAwaitingChecks.string(locale)
        case "mergeable": ForgeText.queueMergeable.string(locale)
        case "locked": ForgeText.queueLocked.string(locale)
        case "unmergeable": ForgeText.queueUnmergeable.string(locale)
        default: raw.replacingOccurrences(of: "_", with: " ").lowercased()
        }
    }

    var body: some View {
        let queue = viewModel.detail?.mergeQueue
        let kind = [PullRequestForgeActionKind.dequeue, .enqueue].first(where: viewModel.canPerform)
        if queue?.enabled == true, kind != nil || queue?.entryState != nil {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Image(systemName: "square.stack.3d.down.right")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(ForgeText.mergeQueue.string(locale))
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                        if let state = queue?.entryState {
                            Text(Self.stateLabel(state, locale: locale))
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    Spacer(minLength: 4)
                    if let kind {
                        GoatSecondaryButton(
                            (kind == .dequeue ? ForgeText.dequeueConfirm : .enqueueConfirm).string(locale),
                            isDisabled: viewModel.isPerformingAction
                        ) {
                            viewModel.requestForgeAction(kind, locale: locale)
                        }
                        .accessibilityLabel((kind == .dequeue ? ForgeText.dequeue : .enqueue).string(locale))
                    }
                }
                .padding(GoatTokens.Layout.cardPadding)
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
            }
        }
    }
}

struct PullRequestForgeConfirmationModifier: ViewModifier {
    let viewModel: PullRequestDetailViewModel
    let locale: Locale

    func body(content: Content) -> some View {
        content.confirmationDialog(
            viewModel.pendingForgeConfirmation?.title ?? "",
            isPresented: Binding(
                get: { viewModel.pendingForgeConfirmation != nil },
                set: { if !$0 { viewModel.pendingForgeConfirmation = nil } }
            ),
            titleVisibility: .visible,
            presenting: viewModel.pendingForgeConfirmation
        ) { pending in
            Button(pending.confirmTitle, role: pending.isDestructive ? .destructive : nil) {
                // The dialog clears the pending action when it closes, so run the one it showed.
                Task { await viewModel.runForgeAction(pending.action, locale: locale) }
            }
            Button(GoatL10n.string(.actionCancel, locale: locale), role: .cancel) {}
        } message: { pending in
            Text(pending.message)
        }
    }
}

/// Asks for the reason the forge shows with a dismissed review. It refuses one without a reason.
struct PullRequestDismissReviewSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @State private var reason = ""
    let review: PullRequestActivityComment
    let viewModel: PullRequestDetailViewModel
    let locale: Locale

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 16) {
                Text(ForgeText.dismissBody.format(locale, review.author?.login ?? "?"))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                GitFormField(title: ForgeText.dismissReason.string(locale)) {
                    TextField(ForgeText.dismissReason.string(locale), text: $reason, axis: .vertical).lineLimit(2...6)
                }
                if viewModel.feedbackIsError, let message = viewModel.feedbackMessage {
                    Text(message).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                }
                Spacer(minLength: 0)
            }
            .padding(20)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(ForgeText.dismissReview.string(locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: locale)) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(ForgeText.dismissConfirm.string(locale), role: .destructive) {
                        Task { if await viewModel.dismissReview(id: review.id, reason: reason, locale: locale) { dismiss() } }
                    }
                    .disabled(viewModel.isPerformingAction || reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDetents([.medium, .large])
        #endif
    }
}

/// Picks a workflow and fills in the inputs it declares.
struct PullRequestDispatchWorkflowSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @State private var form: PullRequestWorkflowForm?
    @State private var isRunning = false
    @State private var errorMessage: String?
    let workflows: [PullRequestDispatchWorkflowItem]
    let locale: Locale
    let onRun: (PullRequestWorkflowForm) async throws -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Menu {
                        ForEach(workflows) { workflow in
                            Button(workflow.name) {
                                form = PullRequestWorkflowForm(workflow: workflow)
                                errorMessage = nil
                            }
                        }
                    } label: {
                        valueRow(ForgeText.workflow.string(locale), form?.workflow.name)
                    }
                    if let form {
                        ForEach(form.workflow.inputs) { field in inputRow(field) }
                    }
                    if let errorMessage {
                        Text(errorMessage).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                    }
                    GitSheetActionButton(
                        ForgeText.runWorkflow.string(locale), systemImage: "play", isDisabled: isRunning || form?.isReady != true
                    ) {
                        Task { await run() }
                    }
                }
                .disabled(isRunning)
                .padding(20)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .modifier(GitNativeSheetHeaderModifier(
                title: ForgeText.runWorkflow.string(locale), closeAccessibilityLabel: GitL10n.close(locale: locale), onClose: { dismiss() }
            ))
        }
        .presentationBackground(palette.sheet.color)
        .onAppear { if form == nil, workflows.count == 1 { form = PullRequestWorkflowForm(workflow: workflows[0]) } }
    }

    private func run() async {
        guard let form else { return }
        isRunning = true
        errorMessage = nil
        defer { isRunning = false }
        do {
            try await onRun(form)
            dismiss()
        } catch {
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    @ViewBuilder
    private func inputRow(_ field: PullRequestDispatchWorkflowInputItem) -> some View {
        let label = (field.description.isEmpty ? field.name : field.description) + (field.required ? " *" : "")
        let options: [String]? = field.kind == "boolean" ? ["true", "false"] : (field.kind == "choice" ? field.options : nil)
        if let options {
            Menu {
                ForEach(options, id: \.self) { option in
                    Button { form?.set(field.name, option) } label: {
                        if form?.values[field.name] == option { Label(option, systemImage: "checkmark") } else { Text(option) }
                    }
                }
            } label: {
                valueRow(label, form?.values[field.name])
            }
        } else {
            GitFormField(title: label) {
                TextField(field.name, text: Binding(
                    get: { form?.values[field.name] ?? "" }, set: { form?.set(field.name, $0) }
                ))
                .autocorrectionDisabled(true)
                #if os(iOS)
                .keyboardType(field.kind == "number" ? .decimalPad : .default)
                .textInputAutocapitalization(.never)
                #endif
            }
        }
    }

    private func valueRow(_ title: String, _ value: String?) -> some View {
        HStack(spacing: 10) {
            Text(title).foregroundStyle(palette.foreground.color).multilineTextAlignment(.leading)
            Spacer(minLength: 8)
            Text(value.flatMap { $0.isEmpty ? nil : $0 } ?? ForgeText.choose.string(locale))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Image(systemName: "chevron.up.chevron.down")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
        .font(.system(size: 16))
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}
