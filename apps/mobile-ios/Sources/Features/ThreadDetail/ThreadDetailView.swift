import Foundation
import Observation
import SwiftUI

public enum ThreadDetailLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(ThreadDetailSnapshot)
    case failed(String)
}

@Observable
@MainActor
public final class ThreadDetailViewModel {
    public let threadID: String
    public let client: any GoatCoreClientProtocol
    public let renderContract: ThreadFeedRenderContract

    public var draftText: String = ""
    public var sendErrorMessage: String?
    public private(set) var isSending: Bool = false
    public private(set) var loadState: ThreadDetailLoadState = .idle

    public init(
        threadID: String,
        client: any GoatCoreClientProtocol,
        renderContract: ThreadFeedRenderContract = .nativeDefault
    ) {
        self.threadID = threadID
        self.client = client
        self.renderContract = renderContract
    }

    /// Switches composer pill corner radius (`27pt` compact / `31pt` multiline) as draft text wraps.
    public var isMultilineDraft: Bool {
        draftText.contains("\n") || draftText.count > 44
    }

    public var composerCornerRadius: CGFloat {
        isMultilineDraft ? GoatTokens.Radius.composerMultiline : GoatTokens.Radius.composerCompact
    }

    public var messages: [ThreadMessageItem] {
        if case .loaded(let detail) = loadState {
            return detail.messages
        }
        return []
    }

    public func load() async {
        loadState = .loading
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID)
            loadState = .loaded(detail)
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func sendDraft() async {
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isSending else { return }
        isSending = true
        sendErrorMessage = nil
        draftText = ""
        defer { isSending = false }

        do {
            let appended = try await client.sendMessage(threadID: threadID, text: trimmed)
            if case .loaded(let existing) = loadState {
                let updated = ThreadDetailSnapshot(
                    summary: existing.summary,
                    messages: existing.messages + [appended],
                    activeModelLabel: existing.activeModelLabel
                )
                loadState = .loaded(updated)
            }
        } catch {
            sendErrorMessage = error.localizedDescription
            // Restore failed submission without overwriting any new text typed during the in-flight send.
            if draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                draftText = rawDraft
            } else {
                draftText = "\(rawDraft)\n\(draftText)"
            }
        }
    }
}

/// Thin 120Hz bottom-anchored Thread Detail surface using `ScrollView` + `LazyVStack` +
/// `.scrollPosition(id:anchor:.bottom)` + `.scrollDismissesKeyboard(.interactively)` (avoiding `List`
/// and inverted `scaleY: -1`). Ready to host `GoatThreadFeedCore` (`UICollectionView` + `reconfigureItems`
/// + `CADisplayLink` frame batching) in M3-A.
public struct ThreadDetailView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable public var viewModel: ThreadDetailViewModel
    @State private var scrolledMessageID: String?

    public init(viewModel: ThreadDetailViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        VStack(spacing: 0) {
            feedBody(palette: palette)
            Divider().overlay(palette.border.color)
            composerBar(palette: palette)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(navigationTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .task(id: viewModel.threadID) {
            await viewModel.load()
            scrolledMessageID = viewModel.messages.last?.id
        }
    }

    private var navigationTitle: String {
        if case .loaded(let detail) = viewModel.loadState {
            return detail.summary.title
        }
        return "Thread"
    }

    @ViewBuilder
    private func feedBody(palette: GoatColorPalette) -> some View {
        switch viewModel.loadState {
        case .idle, .loading:
            VStack(spacing: 10) {
                ProgressView().tint(palette.primary.color)
                Text("Loading conversation")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message):
            VStack(spacing: 12) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 24))
                    .foregroundStyle(palette.warning.color)
                Text("Could not load thread")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 300)
                Button("Retry") {
                    Task { await viewModel.load() }
                }
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.primaryForeground.color)
                .padding(.horizontal, 18)
                .padding(.vertical, 10)
                .background(palette.primary.color)
                .clipShape(Capsule())
                .goatMinTouchTarget()
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .loaded(let detail):
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(detail.messages) { message in
                        messageCard(message, palette: palette)
                            .id(message.id)
                    }
                }
                .scrollTargetLayout()
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .defaultScrollAnchor(.bottom)
            .scrollPosition(id: $scrolledMessageID, anchor: .bottom)
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: detail.messages.last?.id) { _, newLastID in
                if let newLastID {
                    scrolledMessageID = newLastID
                }
            }
        }
    }

    private func messageCard(_ message: ThreadMessageItem, palette: GoatColorPalette) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(message.authorLabel)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Text(message.timestampLabel)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Text(message.body)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            message.role == .user
                ? palette.groupedCard.color
                : palette.card.color
        )
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func composerBar(palette: GoatColorPalette) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let error = viewModel.sendErrorMessage {
                Text(error)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 4)
            }
            HStack(alignment: .bottom, spacing: 10) {
                TextField("Reply to thread", text: $viewModel.draftText, axis: .vertical)
                    .lineLimit(1...6)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.vertical, 10)
                    .padding(.leading, 14)

                Button {
                    Task {
                        await viewModel.sendDraft()
                        scrolledMessageID = viewModel.messages.last?.id
                    }
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(width: 34, height: 34)
                        .background(palette.primary.color)
                        .clipShape(Circle())
                }
                .buttonStyle(.plain)
                .disabled(viewModel.draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || viewModel.isSending)
                .goatMinTouchTarget()
                .padding(.trailing, 4)
                .accessibilityLabel("Send message")
            }
            .background(palette.groupedCard.color)
            .clipShape(
                RoundedRectangle(cornerRadius: viewModel.composerCornerRadius, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: viewModel.composerCornerRadius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }
}
