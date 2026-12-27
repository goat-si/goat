import SwiftUI

/// What a row of the feed can ask for. The feed makes a new one when anything of the thread it shows has changed, and rows compare it by
/// identity. So all rows are drawn again then, and none when the feed only lays out more of them.
///
/// Rows read things nobody observes. A comparison of the row alone would keep those as they were when the row came.
@MainActor
final class ThreadFeedRowActions {
    let disclose: (() -> Void) -> Void
    let openThread: ((String) -> Void)?
    let openTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    let openArtifact: ((GoatTurnArtifactItem) -> Void)?
    let loadDeferredWork: (String) -> Void
    /// What rows find in their environment. SwiftUI cannot compare two closures, so a new one draws every row again that reads it.
    let surroundings: Surroundings

    struct Surroundings {
        var openThreadReference: (@Sendable (String) -> Void)?
        var openFile: (@MainActor @Sendable (String, Int?) -> Void)?
        var loadMedia: (@MainActor @Sendable (String) async throws -> URL)?
        var mcpApp: ThreadMcpAppFeedContext?
        var useTemplate: (@MainActor (ThreadArtifactTemplate) -> Void)?
    }

    init(
        disclose: @escaping (() -> Void) -> Void,
        openThread: ((String) -> Void)?,
        openTurnDiff: ((ThreadFeedCheckpoint) -> Void)?,
        openArtifact: ((GoatTurnArtifactItem) -> Void)?,
        loadDeferredWork: @escaping (String) -> Void,
        surroundings: Surroundings = .init()
    ) {
        self.disclose = disclose
        self.openThread = openThread
        self.openTurnDiff = openTurnDiff
        self.openArtifact = openArtifact
        self.loadDeferredWork = loadDeferredWork
        self.surroundings = surroundings
    }

    private struct Held { weak var input: ThreadFeedRowInput? }

    /// What the rows on screen are made from. The rows keep it, and it keeps these actions.
    private var inputs: [String: Held] = [:]

    /// The same object for a row as long as nothing of it changes.
    func input(_ row: ThreadFeedRow, viewModel: ThreadDetailViewModel, workspace: WorkspaceViewModel?) -> ThreadFeedRowInput {
        let new = ThreadFeedRowInput(row: row, viewModel: viewModel, actions: self, workspace: workspace)
        if let held = inputs[row.id]?.input, held.isSame(as: new) { return held }
        if inputs.count >= 256 { inputs = inputs.filter { $1.input != nil } }
        inputs[row.id] = Held(input: new)
        return new
    }
}

/// Keeps the actions of the rows while the feed shows the same. The feed looks at itself again at the beginning and end of each
/// drag, and nothing of that is for its rows.
@MainActor
final class ThreadFeedRowActionsStore {
    /// What the rows and their actions are made from.
    struct Source: Equatable {
        let rows: [ThreadFeedRow]
        let detail: ThreadDetailSnapshot
        let thread: ObjectIdentifier
        let environmentID: String
        let navigator: ObjectIdentifier?
        /// Which of the actions exist, and which the owner of the feed gave.
        let opens: [Bool]
    }

    private var source: Source?
    /// The actions hold the feed, and the feed holds this store. The rows on screen are what keeps the actions.
    private weak var actions: ThreadFeedRowActions?

    func actions(for source: Source, _ make: () -> ThreadFeedRowActions) -> ThreadFeedRowActions {
        if let actions, self.source == source { return actions }
        let new = make()
        self.source = source
        actions = new
        return new
    }
}

/// What one row of the feed is made from.
@MainActor
final class ThreadFeedRowInput {
    let row: ThreadFeedRow
    let viewModel: ThreadDetailViewModel
    let actions: ThreadFeedRowActions
    /// The snapshot of the workspace this row names a bot or another thread from. Zero for all other rows.
    let snapshot: UInt64

    init(row: ThreadFeedRow, viewModel: ThreadDetailViewModel, actions: ThreadFeedRowActions, workspace: WorkspaceViewModel?) {
        self.row = row
        self.viewModel = viewModel
        self.actions = actions
        snapshot = row.namesOtherThreads ? workspace?.snapshotCommitGeneration ?? 0 : 0
    }

    nonisolated func isSame(as other: ThreadFeedRowInput) -> Bool {
        self === other || (actions === other.actions && snapshot == other.snapshot && viewModel === other.viewModel && row == other.row)
    }
}

/// One row of the feed. SwiftUI leaves it alone while its row, its thread and its actions are the same.
///
/// It holds a single object, and the same one while nothing changes. In the first thread of a process, SwiftUI can take a row for a
/// changed one although it is equal, and it then draws all of them again with each step of the window.
struct ThreadFeedRowHost: View, Equatable {
    let input: ThreadFeedRowInput

    init(row: ThreadFeedRow, viewModel: ThreadDetailViewModel, actions: ThreadFeedRowActions, workspace: WorkspaceViewModel? = nil) {
        input = actions.input(row, viewModel: viewModel, workspace: workspace)
    }

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool { lhs.input.isSame(as: rhs.input) }

    var body: some View {
        ThreadFeedRowView(
            row: input.row,
            viewModel: input.viewModel,
            disclose: input.actions.disclose,
            onOpenThread: input.actions.openThread,
            onOpenTurnDiff: input.actions.openTurnDiff,
            onOpenArtifact: input.actions.openArtifact,
            onLoadDeferredWork: input.actions.loadDeferredWork
        )
    }
}

extension ThreadFeedRow {
    /// The row shows a bot or a thread as the workspace knows it now, which nobody observes.
    var namesOtherThreads: Bool {
        switch self {
        case .message(let row):
            row.message.item.role == .system || row.message.item.inputAttribution == .agent || (row.showsAssistantMeta && row.message.runID != nil)
        case .item, .subagents: true
        case .runFold, .workToggle, .workLog, .thinking: false
        }
    }
}

/// How far the feed is scrolled, in the three steps its upper edge shows. Only that edge is drawn again when it changes.
@MainActor
@Observable
final class ThreadFeedTopFade {
    var bucket: UInt8 = 0
}

struct ThreadFeedTopFadeView: View {
    let fade: ThreadFeedTopFade
    let canvas: Color

    var body: some View {
        ThreadFeedTopEdgeFadeOverlay(canvas: canvas, topScrolledOffset: ThreadFeedCoarseScrollState.fadeOffset(forBucket: fade.bucket))
    }
}
