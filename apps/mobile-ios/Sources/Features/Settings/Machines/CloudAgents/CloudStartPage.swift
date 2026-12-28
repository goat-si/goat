import SwiftUI

/// Starts a cloud session, or hands a session's branch to another agent.
struct CloudStartPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    @Bindable var model: CloudStartModel
    let onStart: (CloudAgentSession) -> Void

    private var title: String { model.isHandoff ? CloudStartText.handOff() : CloudStartText.newSession() }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text(title)
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                        .accessibilityAddTraits(.isHeader)
                }
            }
            #endif
            .task { await model.load() }
            .alert(CloudStartText.anotherTitle(), isPresented: Binding(get: { model.asksForAnother }, set: { if !$0 { model.dismissQuestion() } })) {
                Button(CloudAgentsText.cancel(), role: .cancel) { model.dismissQuestion() }
                Button(CloudStartText.startAnother()) { start(isAnother: true) }
            } message: {
                Text(CloudStartText.anotherBody())
            }
    }

    @ViewBuilder
    private var content: some View {
        if let form = model.form {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    task
                    CloudStartChoices(model: model, form: form)
                    if let problem = CloudStartText.problem(form) {
                        CloudStartNote(text: problem, tone: .problem)
                            .accessibilityIdentifier("cloud-start-problem")
                    }
                    if let notice = model.notice {
                        CloudStartNote(text: notice, tone: .problem)
                            .accessibilityIdentifier("cloud-start-notice")
                    }
                    repository(form)
                    CloudStartNote(text: CloudStartText.cost(providerId: form.account?.providerId), tone: .quiet)
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
                .disabled(model.isStarting)
            }
            #if os(iOS)
            .scrollDismissesKeyboard(.interactively)
            #endif
            .safeAreaInset(edge: .bottom, spacing: 0) { bar(form) }
        } else if let failure = model.loadFailure {
            GoatErrorStateView(title: CloudAgentsText.loadFailed(), message: failure, onRetry: { Task { await model.load() } })
        } else {
            GoatLoadingSkeletonView(label: CloudAgentsText.loading(), rowCount: 4)
        }
    }

    private var task: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(CloudStartText.messageLabel())
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            TextField(CloudStartText.messageHint(isHandoff: model.isHandoff), text: $model.message, axis: .vertical)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(3...10)
                .accessibilityLabel(CloudStartText.messageLabel())
                .accessibilityIdentifier("cloud-start-message")
        }
        .modifier(CloudStartCard(padding: GoatTokens.Layout.cardPadding))
    }

    @ViewBuilder
    private func repository(_ form: CloudStartForm) -> some View {
        let provider = form.account?.provider ?? ""
        switch model.check {
        case .none:
            if model.place == nil { CloudStartNote(text: CloudStartText.emptyFolder(), tone: .quiet) }
        case .checking:
            CloudStartNote(text: CloudStartText.checking(provider), tone: .quiet)
        case .failed(let reason):
            CloudStartNote(text: CloudStartText.checkFailed(reason), tone: .attention)
            checkAgain
        case .done(let check):
            let deciding = check.deciding
            CloudStartNote(
                text: CloudStartText.access(deciding?.access, provider: provider), tone: check.state == "ready" ? .quiet : .attention
            )
            .accessibilityIdentifier("cloud-start-access")
            if check.state != "ready" {
                if let page = deciding?.actionUrl.flatMap(URL.init(string:)) {
                    GoatSecondaryButton(CloudAgentsText.openPage(), isFullWidth: true) { openURL(page) }
                }
                checkAgain
                if check.state == "unverified", !model.isAgreed {
                    GoatSecondaryButton(CloudStartText.startAnyway(), isFullWidth: true) { model.agree() }
                }
            }
        }
    }

    private var checkAgain: some View {
        GoatSecondaryButton(CloudStartText.checkAgain(), isFullWidth: true) { Task { await model.checkRepository(refresh: true) } }
    }

    private func bar(_ form: CloudStartForm) -> some View {
        VStack(spacing: 8) {
            // Nothing would run with a choice that is gone.
            if form.problem == nil {
                Text(CloudStartText.summary(form))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("cloud-start-summary")
            }
            GoatPrimaryButton(
                model.isStarting ? CloudStartText.starting() : CloudStartText.start(), isFullWidth: true, isDisabled: !model.canStart
            ) { start(isAnother: false) }
                .accessibilityIdentifier("cloud-start")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.sheet.color.ignoresSafeArea())
        .overlay(alignment: .top) { Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth) }
    }

    private func start(isAnother: Bool) {
        Task {
            if let session = await model.start(isAnother: isAnother) { onStart(session) }
        }
    }
}

struct CloudStartCard: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let padding: CGFloat

    func body(content: Content) -> some View {
        content
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }
}

struct CloudStartNote: View {
    enum Tone { case quiet, attention, problem }

    @Environment(\.goatPalette) private var palette
    let text: String
    let tone: Tone

    var body: some View {
        Text(text)
            .font(tone == .quiet ? .footnote : .subheadline)
            .foregroundStyle(color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 2)
    }

    private var color: Color {
        switch tone {
        case .quiet: palette.foregroundMuted.color
        case .attention: palette.foreground.color
        case .problem: palette.danger.color
        }
    }
}
