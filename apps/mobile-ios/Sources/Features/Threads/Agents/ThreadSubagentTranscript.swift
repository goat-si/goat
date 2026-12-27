import Foundation
import Observation
import SwiftUI

/// Where a provider's own agent recorded its work: the parent's turn item that names it.
struct ThreadSubagentItemRef: Sendable, Equatable {
    let itemID: String
    let runID: String?
}

/// The work of an agent without a thread of its own (`apps/web/src/agents/AgentTranscript.tsx`): its task, each recorded
/// step and its answer. The host sends tool names and output, never a tool's arguments.
struct ThreadSubagentTranscript: Sendable, Equatable {
    struct Step: Identifiable, Sendable, Equatable {
        enum Kind: Sendable, Equatable { case input, reply, tool, note }

        let id: Int
        let kind: Kind
        /// A tool's name; nil for text.
        var title: String?
        var text: String?
        var failed: Bool
    }

    var task: String?
    var steps: [Step] = []
    /// The host dropped the oldest steps or part of their text.
    var isCut = false
    /// What the agent last said about its progress, for agents without recorded steps.
    var progress: String?
    var result: String?
    var status: ThreadFeedSubagentStatus = .completed

    var isEmpty: Bool { task == nil && steps.isEmpty && progress == nil && result == nil }

    /// Reads the answer of `get_turn_item`: `turnItem` and, beside it, `subagentActivity`.
    init?(answer raw: String) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        let value = (root["value"] as? [String: Any]) ?? root
        guard let item = (value["turnItem"] as? [String: Any]) ?? (value["item"] as? [String: Any]) else { return nil }
        let body = item.merging((item["body"] as? [String: Any]) ?? [:]) { _, inner in inner }
        task = (body["prompt"] as? String)?.feedTrimmedNonEmpty
        result = (body["result"] as? String)?.feedTrimmedNonEmpty
        status = LiveGoatCoreClientFeedProjection.projectedSubagentStatus(((body["status"] as? String) ?? "completed").lowercased())
        let activity = value["subagentActivity"] as? [String: Any]
        isCut = (activity?["truncated"] as? Bool) ?? false
        steps = Self.steps((activity?["steps"] as? [[String: Any]]) ?? [], task: task, result: result)
        let progress = (body["progress"] as? String)?.feedTrimmedNonEmpty
        self.progress = steps.isEmpty && progress != result ? progress : nil
    }

    /// A model step names the tools it called, and their output follows in steps of its own. Each output joins its call.
    private static func steps(_ wire: [[String: Any]], task: String?, result: String?) -> [Step] {
        var steps: [Step] = []
        var waiting: [(index: Int, name: String)] = []
        func append(_ kind: Step.Kind, title: String? = nil, text: String?, failed: Bool) {
            steps.append(Step(id: steps.count, kind: kind, title: title, text: text, failed: failed))
        }
        for (index, step) in wire.enumerated() {
            let text = (step["text"] as? String)?.feedTrimmedNonEmpty
            let tools = ((step["tools"] as? [String]) ?? []).compactMap(\.feedTrimmedNonEmpty)
            let failed = (step["error"] as? Bool) ?? false
            switch step["kind"] as? String {
            case "input":
                waiting = []
                if let text, !(index == 0 && text == task) { append(.input, text: text, failed: false) }
            case "model":
                waiting = []
                if let text, !(index == wire.count - 1 && text == result) { append(.reply, text: text, failed: failed) }
                for tool in tools {
                    waiting.append((steps.count, tool))
                    append(.tool, title: label(tool), text: nil, failed: failed)
                }
            case "tool_output":
                let match = tools.count == 1 ? waiting.firstIndex { $0.name == tools[0] } : (waiting.isEmpty ? nil : 0)
                if let match {
                    let call = waiting.remove(at: match)
                    steps[call.index].text = text
                    steps[call.index].failed = steps[call.index].failed || failed
                } else {
                    append(.tool, title: tools.isEmpty ? nil : tools.map(label).joined(separator: ", "), text: text, failed: failed)
                }
            default:
                waiting = []
                if let note = text ?? tools.map(label).joined(separator: ", ").feedTrimmedNonEmpty { append(.note, text: note, failed: failed) }
            }
        }
        return steps
    }

    private static func label(_ tool: String) -> String { GoatToolLabels.label(toolName: tool, input: nil) ?? tool }
}

/// The agent works, and its thread has no item of it yet.
struct ThreadSubagentNotRecordedYet: Error {}

/// Reads the transcript, and again every few seconds while the agent works.
@Observable
@MainActor
final class ThreadSubagentTranscriptModel: Identifiable {
    enum State: Equatable { case loading, loaded(ThreadSubagentTranscript), failed(String) }

    let id = UUID()
    let title: String
    let modelLabel: String?
    private(set) var state: State = .loading
    /// The agent works and nothing of it is recorded yet. The model goes on looking.
    private(set) var isAwaited = false
    @ObservationIgnored private let load: @MainActor () async throws -> String
    @ObservationIgnored private let pollInterval: Duration

    init(title: String, modelLabel: String?, pollInterval: Duration = .seconds(3), load: @escaping @MainActor () async throws -> String) {
        self.title = title
        self.modelLabel = modelLabel
        self.pollInterval = pollInterval
        self.load = load
    }

    func follow() async {
        while !Task.isCancelled {
            await reload()
            if !isAwaited {
                guard case .loaded(let transcript) = state, transcript.status.isActive else { return }
            }
            try? await Task.sleep(for: pollInterval)
        }
    }

    func reload() async {
        do {
            let raw = try await load()
            guard !Task.isCancelled else { return }
            guard let transcript = ThreadSubagentTranscript(answer: raw) else {
                throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentLoadFailed(GoatL10n.activeLocale))
            }
            isAwaited = false
            state = .loaded(transcript)
        } catch is ThreadSubagentNotRecordedYet {
            isAwaited = !Task.isCancelled
        } catch {
            // What is on the screen stays when only a later read fails.
            if Task.isCancelled || ThreadDetailViewModel.isCancellation(error) { return }
            isAwaited = false
            if case .loaded = state { return }
            state = .failed(GoatCoreError.userFacingMessage(for: error))
        }
    }

    func retry() async {
        state = .loading
        await follow()
    }
}

struct ThreadSubagentTranscriptSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    let model: ThreadSubagentTranscriptModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        NavigationStack {
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .background(palette.sheet.color.ignoresSafeArea())
                .navigationTitle(formatSubagentDisplayTitle(model.title))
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
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .task { await model.follow() }
    }

    @ViewBuilder
    private var content: some View {
        switch model.state {
        case .loading:
            ProgressView().padding(.top, 48)
        case .failed(let message):
            VStack(spacing: 12) {
                Text(ThreadConversationL10n.agentLoadFailed(effectiveLocale)).font(.headline).foregroundStyle(palette.foreground.color)
                Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color).multilineTextAlignment(.center)
                Button(ThreadConversationL10n.retry(effectiveLocale)) { Task { await model.retry() } }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .padding(24)
        case .loaded(let transcript):
            ScrollView { ThreadSubagentTranscriptContent(transcript: transcript, modelLabel: model.modelLabel) }
        }
    }
}

struct ThreadSubagentTranscriptContent: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let transcript: ThreadSubagentTranscript
    let modelLabel: String?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 16) {
            Text([transcript.status.label, modelLabel].compactMap { $0 }.joined(separator: " · "))
                .font(.footnote)
                .foregroundStyle(transcript.status == .failed ? palette.danger.color : palette.foregroundMuted.color)
            if let task = transcript.task { section(ThreadConversationL10n.agentTask(effectiveLocale)) { prose(task) } }
            if transcript.isCut { muted(ThreadConversationL10n.agentStepsCut(effectiveLocale)) }
            ForEach(transcript.steps) { step($0) }
            if let progress = transcript.progress { muted(progress) }
            if transcript.steps.isEmpty, transcript.progress == nil, transcript.result == nil {
                muted(ThreadConversationL10n.agentNoActivity(effectiveLocale))
            }
            if let result = transcript.result { section(ThreadConversationL10n.agentResult(effectiveLocale)) { prose(result) } }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(20)
    }

    @ViewBuilder
    private func step(_ step: ThreadSubagentTranscript.Step) -> some View {
        switch step.kind {
        case .input: section(ThreadConversationL10n.agentTask(effectiveLocale)) { prose(step.text ?? "") }
        case .reply: prose(step.text ?? "")
        case .note: muted(step.text ?? "")
        case .tool:
            VStack(alignment: .leading, spacing: 4) {
                Label(
                    step.title.map { ThreadWorkLogL10n.stepTitle($0, effectiveLocale) } ?? ThreadConversationL10n.agentToolOutput(effectiveLocale),
                    systemImage: step.failed ? "exclamationmark.circle" : "wrench"
                )
                .font(.subheadline.weight(.medium))
                    .foregroundStyle(step.failed ? palette.danger.color : palette.foreground.color)
                if let output = step.text {
                    Text(output)
                        .font(.caption.monospaced())
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(12)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private func section(_ title: String, @ViewBuilder _ content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.footnote.weight(.semibold)).foregroundStyle(palette.foregroundMuted.color)
            content()
        }
        .accessibilityElement(children: .contain)
    }

    private func prose(_ text: String) -> some View { ThreadMarkdownRendererView(markdown: text).textSelection(.enabled) }

    private func muted(_ text: String) -> some View { Text(text).font(.footnote).foregroundStyle(palette.foregroundMuted.color) }
}
