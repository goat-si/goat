import SwiftUI

/// A long reply that was laid out beyond the screen, with only the first of its parts so far. A part is a text, a code block, a table or
/// anything else between them. The others follow a few in each display frame, because all of them at once take longer than a
/// frame. It begins at the end the reader comes to, and the part they can see is always there.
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
    /// The row is above the reader, who comes to its end first.
    @ObservationIgnored let isAbove: Bool
    /// How high the parts are that are there.
    @ObservationIgnored var laidOut: CGFloat = 0
    /// The feed was laid out with all parts.
    @ObservationIgnored var isSettled = false
    @ObservationIgnored private var total: Int?
    @ObservationIgnored private var waits = 0
    @ObservationIgnored private var held: (text: String, segments: [ThreadMarkdownRenderSegment])?

    init(height: CGFloat, isAbove: Bool = false) {
        self.height = height
        self.isAbove = isAbove
    }

    /// The part of the row that is still empty, when the row stands between these edges.
    func gap(from minY: CGFloat, to maxY: CGFloat) -> ClosedRange<CGFloat>? {
        guard !isComplete, laidOut < maxY - minY else { return nil }
        return isAbove ? minY...maxY - laidOut : minY + laidOut...maxY
    }

    /// Adds the next parts, and as many as are likely to fill `missing` points.
    func addParts(filling missing: CGFloat = 0) {
        guard !isComplete else { return }
        guard let total else {
            // Not drawn yet, or a row that shows its text in another way and has no parts.
            waits += 1
            if waits > 4 { finish() }
            return
        }
        if parts >= total { return finish() }
        let each = max(24, laidOut / CGFloat(max(1, parts)))
        parts += max(Self.partsPerFrame, Int((missing / each).rounded(.up)))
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
        return isAbove ? segments.suffix(parts) : segments.prefix(parts)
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
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { build?.laidOut = $0 }
            .frame(minHeight: build.flatMap { $0.isComplete ? nil : $0.height }, alignment: build?.isAbove == true ? .bottom : .top)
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
