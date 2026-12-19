import Foundation
import Observation
import SwiftUI

public struct ThreadGitActionFailureMessage: Sendable, Equatable, Hashable {
    public let title: String
    public let description: String?

    public init(title: String, description: String? = nil) {
        self.title = title
        self.description = description
    }
}

/// Shared per-thread Git failure notification store (RN `useGitActionResultNotification` in `gitSheetComponents.tsx:28-51`).
@MainActor
@Observable
public final class ThreadGitActionFeedbackStore {
    public static let shared = ThreadGitActionFeedbackStore()

    private var failuresByThread: [GoatThreadRef: ThreadGitActionFailureMessage] = [:]

    public init() {}

    public func failure(for thread: GoatThreadRef) -> ThreadGitActionFailureMessage? {
        failuresByThread[thread]
    }

    public func recordFailure(title: String, description: String?, for thread: GoatThreadRef) {
        failuresByThread[thread] = ThreadGitActionFailureMessage(title: title, description: description)
    }

    public func dismiss(for thread: GoatThreadRef) {
        failuresByThread.removeValue(forKey: thread)
    }

    public func clearAll() {
        failuresByThread.removeAll()
    }
}

/// RN `GitActionFailure` card (`gitSheetComponents.tsx:28-51`) rendered at the top of Git sheets and Review.
public struct ThreadGitActionFailureBanner: View {
    @Environment(\.goatPalette) private var palette
    public let thread: GoatThreadRef
    public var store: ThreadGitActionFeedbackStore

    public init(thread: GoatThreadRef, store: ThreadGitActionFeedbackStore = .shared) {
        self.thread = thread
        self.store = store
    }

    public var body: some View {
        if let failure = store.failure(for: thread) {
            VStack(alignment: .leading, spacing: 6) {
                Text(failure.title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.danger.color)
                if let description = failure.description, !description.isEmpty {
                    Text(description)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
                Button("Dismiss") {
                    store.dismiss(for: thread)
                }
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .buttonStyle(.plain)
                .frame(minHeight: 32)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityElement(children: .contain)
        }
    }
}
