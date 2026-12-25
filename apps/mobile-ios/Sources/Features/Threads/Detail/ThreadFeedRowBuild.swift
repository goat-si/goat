import SwiftUI

/// A long reply that was laid out beyond the screen, with only the first of its parts so far. A part is a text, a code block, a table or
/// anything else between them. The others follow in the next display frames, because all of them at once take longer than a frame.
/// All are there before the reply comes on screen, so nobody sees one that is not complete.
@MainActor
@Observable
final class ThreadFeedRowBuild {
    static let partsPerFrame = 2
    /// Shorter replies come at once.
    nonisolated static let shortest = 1_200

    /// How many parts are laid out.
    private(set) var parts = ThreadFeedRowBuild.partsPerFrame
    private(set) var isComplete = false
    /// The space the row takes until it is complete.
    @ObservationIgnored let height: CGFloat
    @ObservationIgnored private var total: Int?
    @ObservationIgnored private var waits = 0
    @ObservationIgnored private var held: (text: String, segments: [ThreadMarkdownRenderSegment])?

    init(height: CGFloat) { self.height = height }

    /// Adds the next parts, and so many that all are there in `frames` display frames.
    func addParts(within frames: CGFloat = .infinity) {
        guard !isComplete else { return }
        guard let total else {
            // Not drawn yet, or a row that shows its text in another way and has no parts.
            waits += 1
            if waits > 4 { finish() }
            return
        }
        if parts >= total { return finish() }
        parts += max(Self.partsPerFrame, Int((CGFloat(total - parts) / max(1, frames)).rounded(.up)))
    }

    func finish() {
        guard !isComplete else { return }
        isComplete = true
        held = nil
    }

    /// The parts to lay out now. The same text gives the same values each time, so that parts that are there are left alone.
    func shown(of text: String, _ make: () -> [ThreadMarkdownRenderSegment]) -> ArraySlice<ThreadMarkdownRenderSegment> {
        guard !isComplete else { return make()[...] }
        let segments: [ThreadMarkdownRenderSegment]
        if let held, held.text == text { segments = held.segments } else {
            segments = make()
            held = (text, segments)
        }
        total = segments.count
        return segments.prefix(parts)
    }
}

private struct ThreadFeedRowBuildKey: EnvironmentKey {
    static let defaultValue: ThreadFeedRowBuild? = nil
}

extension EnvironmentValues {
    /// Set on a reply that is laid out in steps. Everything else is laid out at once.
    var threadFeedRowBuild: ThreadFeedRowBuild? {
        get { self[ThreadFeedRowBuildKey.self] }
        set { self[ThreadFeedRowBuildKey.self] = newValue }
    }
}

/// Hands a row its build, and keeps the row's space until it is complete.
struct ThreadFeedRowBuildModifier: ViewModifier {
    let build: ThreadFeedRowBuild?

    func body(content: Content) -> some View {
        content
            .environment(\.threadFeedRowBuild, build)
            .frame(minHeight: build.flatMap { $0.isComplete ? nil : $0.height }, alignment: .top)
    }
}

extension ThreadFeedRow {
    /// A settled reply that takes longer than a frame to lay out.
    var isLongReply: Bool {
        guard case .message(let row) = self else { return false }
        let message = row.message.item
        return message.role == .assistant && !message.isStreaming && message.body.utf8.count >= ThreadFeedRowBuild.shortest
    }
}
