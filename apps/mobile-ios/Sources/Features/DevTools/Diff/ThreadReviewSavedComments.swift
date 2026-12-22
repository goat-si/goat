import SwiftUI

/// Review comments waiting in the thread's unsent draft, shown on the lines they were written for (RN useReviewDiffData.ts).
enum ThreadReviewSavedComments {
    struct Placement: Equatable {
        var fileLevel: [ReviewInlineComment] = []
        var byLineIndex: [Int: [ReviewInlineComment]] = [:]

        var isEmpty: Bool { fileLevel.isEmpty && byLineIndex.isEmpty }
    }

    /// The machine the thread names, without asking a connection.
    static func environmentID(of thread: GoatThreadRef) -> String? {
        let named = thread.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        if !named.isEmpty { return named }
        return HostScopedThreadID.environmentID(from: thread.threadId).flatMap { $0.isEmpty ? nil : $0 }
    }

    static func draftKey(environmentID: String, rawThreadID: String) -> String {
        ComposerDraftStore.key(
            environmentID: environmentID,
            threadID: HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        )
    }

    static func draftKey(for thread: GoatThreadRef) -> String? {
        environmentID(of: thread).map {
            draftKey(environmentID: $0, rawThreadID: HostScopedThreadID.rawThreadID(from: thread.threadId))
        }
    }

    static func load(for thread: GoatThreadRef, store: ComposerDraftStore = .live) -> [ReviewInlineComment] {
        guard let text = draftKey(for: thread).flatMap({ store.draft(for: $0)?.text }), text.contains("<review_comment") else { return [] }
        return ReviewCommentMarkup.parse(text)
    }

    /// A comment sits under its last line while those lines still read the same. After the diff moved on it goes to the
    /// top of its file, so it never points at a line it was not written for.
    static func place(_ comments: [ReviewInlineComment], in file: ReviewRenderableFile) -> Placement {
        var placement = Placement()
        for comment in comments where comment.filePath == file.path {
            let target = ReviewCommentTarget(
                sectionId: comment.sectionID, sectionTitle: comment.sectionTitle, filePath: file.path, lines: file.lineRows,
                startIndex: comment.startIndex, endIndex: comment.endIndex
            )
            if file.lineRows.indices.contains(comment.endIndex),
               ReviewCommentFormatter.formatSelectedDiff(target) == comment.diff {
                placement.byLineIndex[comment.endIndex, default: []].append(comment)
            } else {
                placement.fileLevel.append(comment)
            }
        }
        return placement
    }
}

struct ReviewSavedCommentCard: View {
    @Environment(\.goatPalette) private var palette
    let comment: ReviewInlineComment
    let locale: Locale
    /// Without word wrap the card sits in the code's sideways scroll view. It keeps that view's width and wraps.
    var fillsScrollView = false

    var body: some View {
        if fillsScrollView {
            card.containerRelativeFrame(.horizontal, alignment: .leading)
        } else {
            card
        }
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(ThreadReviewSectionL10n.savedComment(comment.rangeLabel, locale: locale))
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
            Text(comment.text)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(palette.groupedCard.color)
        .accessibilityElement(children: .combine)
    }
}
