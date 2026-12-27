import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// One agent of a workflow: its numbers, what it did, and a way to the agents beside it.
struct WorkflowAgentTranscriptSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    /// The latest state of the run, so an open sheet follows it.
    let run: FfiWorkflowRunView
    let transcript: (FfiWorkflowAgent) -> ThreadSubagentTranscriptModel?
    /// Agents keep their index while their order changes.
    @State private var selected: UInt32
    @State private var model: ThreadSubagentTranscriptModel?

    init(run: FfiWorkflowRunView, first: UInt32, transcript: @escaping (FfiWorkflowAgent) -> ThreadSubagentTranscriptModel?) {
        self.run = run
        self.transcript = transcript
        _selected = State(initialValue: first)
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    /// In start order, so Previous and Next do not jump while states change.
    static func siblings(_ run: FfiWorkflowRunView) -> [FfiWorkflowAgent] {
        run.listedAgents.sorted { $0.index < $1.index }
    }

    var body: some View {
        let agents = Self.siblings(run)
        let place = agents.firstIndex { $0.index == selected }
        let agent = place.map { agents[$0] }
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if let agent { WorkflowAgentFacts(agent: agent, run: run).padding([.horizontal, .top], 20) }
                    work(of: agent)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(agent?.label ?? ThreadWorkflowCopy.workflow(effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: { Image(systemName: "xmark") }
                        .tint(palette.foreground.color)
                        .accessibilityLabel(GoatL10n.sourceText("Close", ko: "닫기", locale: effectiveLocale))
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if agents.count > 1, let place {
                    WorkflowAgentSwitcher(agents: agents, runIsActive: run.isActive, place: place) { selected = $0 }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        // A waiting agent gets its id when it starts, and then there is work to read.
        .task(id: [String(selected), agent?.agentId ?? "", agent.map { "\($0.state)" } ?? "", String(run.isActive)]) {
            let next = agent.flatMap(transcript)
            model = next
            await next?.follow()
        }
    }

    @ViewBuilder
    private func work(of agent: FfiWorkflowAgent?) -> some View {
        if agent?.agentId == nil {
            Text(ThreadWorkflowCopy.notStarted(effectiveLocale))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(20)
        } else if let model {
            switch model.state {
            case .loading where model.isAwaited:
                Text(ThreadConversationL10n.agentNoActivity(effectiveLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(20)
            case .loading:
                ProgressView().frame(maxWidth: .infinity).padding(.top, 32)
            case .failed(let message):
                VStack(alignment: .leading, spacing: 8) {
                    Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                    Button(ThreadConversationL10n.retry(effectiveLocale)) { Task { await model.retry() } }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .padding(20)
            case .loaded(let transcript):
                ThreadSubagentTranscriptContent(transcript: transcript, modelLabel: nil)
            }
        }
    }
}

/// The numbers of one agent. The card leaves them out.
struct WorkflowAgentFacts: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let agent: FfiWorkflowAgent
    let run: FfiWorkflowRunView

    private struct Fact { let name: String, value: String }

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let mark = ThreadWorkflowCopy.mark(agent.state, runIsActive: run.isActive, effectiveLocale)
        VStack(alignment: .leading, spacing: 8) {
            Label(mark.label, systemImage: mark.symbol).foregroundStyle(mark.ink(palette)).fontWeight(.medium)
            if let error = agent.error { Text(error).foregroundStyle(palette.foreground.color).textSelection(.enabled) }
            ForEach(facts(effectiveLocale), id: \.name) { fact in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(fact.name).foregroundStyle(palette.foregroundMuted.color)
                    Text(fact.value)
                        .monospacedDigit()
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .font(.subheadline)
    }

    private func facts(_ locale: Locale) -> [Fact] {
        var facts: [Fact] = []
        if let phase = run.phases.first(where: { $0.index == agent.phaseIndex }) {
            facts.append(Fact(name: ThreadWorkflowCopy.phaseTitle(locale), value: phase.title))
        }
        if let model = agent.model { facts.append(Fact(name: ThreadWorkflowCopy.model(locale), value: model)) }
        if let tokens = agent.tokens {
            facts.append(Fact(name: ThreadWorkflowCopy.tokens(locale), value: UsageFormatting.formatTokens(Double(tokens))))
        }
        if let calls = agent.toolCalls { facts.append(Fact(name: ThreadWorkflowCopy.toolCalls(locale), value: String(calls))) }
        if let duration = agent.durationMs {
            facts.append(Fact(
                name: ThreadWorkflowCopy.duration(locale),
                value: ThreadWorkLogText.formatDuration(milliseconds: Double(duration), locale: locale)
            ))
        }
        return facts
    }
}

/// Previous, the list of all agents, and Next.
struct WorkflowAgentSwitcher: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let agents: [FfiWorkflowAgent]
    let runIsActive: Bool
    let place: Int
    let select: (UInt32) -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 8) {
            step(-1, "chevron.left", ThreadWorkflowCopy.previous(effectiveLocale))
            // ImageRenderer cannot draw a menu.
            if staticRendering {
                placeLabel(effectiveLocale)
            } else {
                Menu {
                    ForEach(agents, id: \.index) { agent in
                        let mark = ThreadWorkflowCopy.mark(agent.state, runIsActive: runIsActive, effectiveLocale)
                        Button { select(agent.index) } label: { Label("\(agent.label), \(mark.label)", systemImage: mark.symbol) }
                    }
                } label: {
                    placeLabel(effectiveLocale)
                }
            }
            step(1, "chevron.right", ThreadWorkflowCopy.next(effectiveLocale))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 4)
        .background(palette.sheet.color)
    }

    private func placeLabel(_ locale: Locale) -> some View {
        Text(ThreadWorkflowCopy.agent(place + 1, agents.count, locale))
            .font(.subheadline)
            .monospacedDigit()
            .foregroundStyle(palette.foreground.color)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }

    private func step(_ by: Int, _ symbol: String, _ label: String) -> some View {
        let isPossible = agents.indices.contains(place + by)
        return Button { if isPossible { select(agents[place + by].index) } } label: {
            Image(systemName: symbol)
                .foregroundStyle(palette.foreground.color)
                .opacity(isPossible ? 1 : 0.4)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .disabled(!isPossible)
        .accessibilityLabel(label)
    }
}
