import Observation
import SwiftUI

/// Publishes a folder without a remote to GitHub (WEB forge/PublishRepositoryDialog.tsx).
@MainActor
@Observable
public final class GitPublishViewModel {
    private let thread: GoatThreadRef
    private let client: (any GoatGitRemoteClientProtocol)?
    private let folderName: String
    private let feedbackStore: ThreadGitActionFeedbackStore

    public var repository = ""
    public var isPrivate = true
    public private(set) var account: String?
    public private(set) var accountDetail: String?
    public private(set) var isLoading = false
    public private(set) var hasLoaded = false
    public private(set) var isPublishing = false
    public private(set) var errorMessage: String?

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        folder: String?,
        feedbackStore: ThreadGitActionFeedbackStore = .shared
    ) {
        self.thread = thread
        self.client = client as? any GoatGitRemoteClientProtocol
        self.feedbackStore = feedbackStore
        let last = (folder ?? "").split(separator: "/").last.map(String.init) ?? ""
        self.folderName = String(last.map { Self.isNameCharacter($0) ? $0 : "-" })
    }

    private static func isNameCharacter(_ character: Character) -> Bool {
        character.isASCII && (character.isLetter || character.isNumber || "-_.".contains(character))
    }

    static func isRepositoryName(_ value: String) -> Bool {
        let parts = value.split(separator: "/", omittingEmptySubsequences: false)
        return parts.count == 2 && parts.allSatisfy { !$0.isEmpty && $0.allSatisfy(isNameCharacter) }
    }

    private var trimmedRepository: String { repository.trimmingCharacters(in: .whitespacesAndNewlines) }

    public var canPublish: Bool {
        !isPublishing && client != nil && account != nil && Self.isRepositoryName(trimmedRepository)
    }

    public func load() async {
        guard let client, !isLoading else { return }
        isLoading = true
        errorMessage = nil
        defer {
            isLoading = false
            hasLoaded = true
        }
        do {
            let found = try await client.loadGitPublishAccount(thread: thread)
            account = found.login
            accountDetail = found.detail
            if repository.isEmpty, let login = found.login { repository = "\(login)/\(folderName)" }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Nil when nothing was published; errorMessage then says why.
    @discardableResult
    public func publish(locale: Locale = GoatL10n.activeLocale) async -> GitPublishOutcome? {
        guard canPublish, let client, let account else { return nil }
        isPublishing = true
        errorMessage = nil
        defer { isPublishing = false }
        let token = feedbackStore.beginRunning(label: ForgeText.publishing.string(locale), for: thread)
        do {
            let outcome = try await client.publishThreadRepository(
                thread: thread, input: GitPublishInput(repository: trimmedRepository, account: account, isPrivate: isPrivate)
            )
            let text: ForgeText = outcome.isPushed ? .published : .publishedWithoutPush
            feedbackStore.recordSuccess(
                title: text.format(locale, outcome.nameWithOwner), description: nil, prUrl: nil, for: thread, actionToken: token
            )
            return outcome
        } catch {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            errorMessage = error.localizedDescription
            return nil
        }
    }
}

struct GitPublishSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @State private var viewModel: GitPublishViewModel
    private let locale: Locale
    private let onPublished: () async -> Void

    init(viewModel: GitPublishViewModel, locale: Locale, onPublished: @escaping () async -> Void) {
        _viewModel = State(initialValue: viewModel)
        self.locale = locale
        self.onPublished = onPublished
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    accountLine
                    GitFormField(title: ForgeText.repository.string(locale)) {
                        TextField("owner/name", text: $viewModel.repository)
                            .autocorrectionDisabled(true)
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                    }
                    GitFormToggle(
                        title: ForgeText.privateRepository.string(locale),
                        detail: (viewModel.isPrivate ? ForgeText.privateHint : ForgeText.publicHint).string(locale),
                        isOn: $viewModel.isPrivate
                    )
                    if let error = viewModel.errorMessage {
                        Text(GitL10n.displayedMessage(error, locale: locale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    GitSheetActionButton(
                        (viewModel.isPublishing ? ForgeText.publishing : .publish).string(locale),
                        systemImage: "icloud.and.arrow.up",
                        isDisabled: !viewModel.canPublish
                    ) {
                        Task {
                            guard await viewModel.publish(locale: locale) != nil else { return }
                            dismiss()
                            await onPublished()
                        }
                    }
                }
                .disabled(viewModel.isPublishing)
                .padding(20)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .modifier(GitNativeSheetHeaderModifier(
                title: ForgeText.publishToGitHub.string(locale),
                closeAccessibilityLabel: GitL10n.close(locale: locale),
                onClose: { dismiss() }
            ))
        }
        .interactiveDismissDisabled(viewModel.isPublishing)
        .presentationBackground(palette.sheet.color)
        .task { await viewModel.load() }
    }

    @ViewBuilder
    private var accountLine: some View {
        if let account = viewModel.account {
            Text(ForgeText.publishingAs.format(locale, account))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        } else if viewModel.hasLoaded, viewModel.errorMessage == nil {
            VStack(alignment: .leading, spacing: 8) {
                Text(ForgeText.publishNeedsSignIn.string(locale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
                GitSheetActionButton(GitL10n.retry(locale: locale), systemImage: "arrow.clockwise", tone: .secondary, isDisabled: viewModel.isLoading) {
                    Task { await viewModel.load() }
                }
            }
        } else if viewModel.isLoading {
            ProgressView().controlSize(.small)
        }
    }
}

// MARK: - Shared form rows

struct GitFormField<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.foreground.color)
                .accessibilityHidden(true)
            content()
                .font(.system(size: 16))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                .frame(minHeight: 46)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .accessibilityLabel(title)
        }
    }
}

struct GitFormToggle: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var detail: String?
    @Binding var isOn: Bool

    var body: some View {
        Toggle(isOn: $isOn) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 16))
                    .foregroundStyle(palette.foreground.color)
                if let detail {
                    Text(detail)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .tint(palette.primary.color)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }
}
