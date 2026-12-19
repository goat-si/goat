import Foundation
import Observation
import SwiftUI

/// Transitional compatibility adapter kept only so untouched `WorkspacePullRequestSheets.swift`
/// compiles on trunk without editing `Features/Workspace`. Renders the new RN `ThreadReviewScreen`;
/// remove once `WorkspacePullRequestDiffSheet` is deleted.
@MainActor
@Observable
public final class DiffViewerViewModel {
    public let threadID: String?
    public let initialScope: DiffScope
    public let initialFilePath: String?
    public let client: any GoatCoreClientProtocol

    public var threadRef: GoatThreadRef {
        GoatThreadRef(environmentId: "default", threadId: threadID ?? "default")
    }

    public init(
        threadID: String? = nil,
        initialScope: DiffScope = .workingTree,
        initialFilePath: String? = nil,
        client: any GoatCoreClientProtocol
    ) {
        self.threadID = threadID
        self.initialScope = initialScope
        self.initialFilePath = initialFilePath
        self.client = client
    }
}

/// Transitional compatibility view forwarding `WorkspacePullRequestDiffSheet` to `ThreadReviewScreen`.
public struct DiffViewerView: View {
    public let viewModel: DiffViewerViewModel

    public init(viewModel: DiffViewerViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            ThreadReviewScreen(thread: viewModel.threadRef, client: viewModel.client)
        }
    }
}

/// Kept for untouched `PullRequestsComponents.swift:366` until the Pull Requests lane replaces it.
struct DiffReviewCommentPreviewCard: View {
    @Environment(\.goatPalette) private var palette
    let comment: PrReviewCommentItem
    var isEmbedded: Bool = true

    var body: some View {
        let content = VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Image(systemName: "text.bubble")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                Text(comment.author)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foreground.color)
                if let line = comment.line {
                    Text("L\(line)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer()
                if !comment.resolved {
                    Text("Open")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            Text(comment.body)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
        }
        .padding(10)

        if isEmbedded {
            content
        } else {
            content
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
    }
}
