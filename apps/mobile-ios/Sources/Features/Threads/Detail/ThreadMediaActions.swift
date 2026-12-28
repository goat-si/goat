import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

private struct ThreadWorkspaceRootKey: EnvironmentKey {
    static let defaultValue: String? = nil
}

extension EnvironmentValues {
    /// The thread's workspace root, for full and relative media paths (RN passes `workspaceRoot` to
    /// `resolveMarkdownMediaPreview`). Nil until the thread screen supplies it.
    var threadWorkspaceRoot: String? {
        get { self[ThreadWorkspaceRootKey.self] }
        set { self[ThreadWorkspaceRootKey.self] = newValue }
    }
}

/// RN `MediaActionsMenu`: the item's actions in a menu (viewer header).
struct ThreadMediaActionsMenu: View {
    @Environment(\.locale) private var locale
    let item: ThreadMediaItem
    let url: URL?
    var context = ThreadMediaContext()
    /// Called before "Open in file viewer" navigates, so the viewer closes first (RN `onOpenFile`).
    var onOpenFile: (() -> Void)?

    var body: some View {
        Menu {
            ThreadMediaActions(item: item, url: url, context: context, onOpenFile: onOpenFile)
        } label: {
            Image(systemName: "ellipsis.circle").font(.system(size: 20)).frame(width: 44, height: 44)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .accessibilityLabel(GoatL10n.sourceText("Media actions", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}

/// The action buttons themselves, shared by the menu and the thumbnail's context menu.
struct ThreadMediaActions: View {
    @Environment(\.goatHaptics) private var haptics
    let item: ThreadMediaItem
    let url: URL?
    var context = ThreadMediaContext()
    var onOpenFile: (() -> Void)?

    var body: some View {
        // Copy image and Save or share stay listed while the media has not loaded, disabled as RN disables them
        // (state/mediaActions.ts:217-232), so the menu keeps RN's shape.
        ForEach(Array(item.actions(workspaceRoot: context.workspaceRoot, canOpenFile: context.openFile != nil).enumerated()), id: \.offset) { _, action in
            button(action).disabled(ThreadMediaActions.needsLoadedMedia(action) && url == nil)
        }
    }

    static func needsLoadedMedia(_ action: ThreadMediaAction) -> Bool {
        switch action {
        case .copyImage, .saveOrShare: true
        default: false
        }
    }

    private func button(_ action: ThreadMediaAction) -> some View {
        Button(action.title, systemImage: action.systemImage) { run(action) }
    }

    private func run(_ action: ThreadMediaAction) {
        switch action {
        case .copyFullPath(let text), .copyRelativePath(let text), .copyURL(let text):
            copyText(text)
        case .openInFileViewer(let path):
            guard let openFile = context.openFile else { return }
            onOpenFile?()
            Task { @MainActor in openFile(path, nil) }
        case .copyImage:
            guard let url else { return }
            Task { @MainActor in
                #if canImport(UIKit)
                let data = url.isFileURL ? try? Data(contentsOf: url) : try? await URLSession.shared.data(from: url).0
                if let data, let image = UIImage(data: data) {
                    UIPasteboard.general.image = image
                    haptics?.selectionTick()
                } else {
                    ThreadMediaSharePresenter.alert(title: GoatL10n.sourceText("Could not copy image"), message: GoatL10n.sourceText("Try again."))
                }
                #endif
            }
        case .saveOrShare:
            guard let url else { return }
            let item = item
            Task { @MainActor in
                do {
                    ThreadMediaSharePresenter.share(try await ThreadMediaShare.shareableFile(for: item, loadedURL: url))
                } catch {
                    ThreadMediaSharePresenter.alert(title: GoatL10n.sourceText("Could not share file"), message: error.localizedDescription)
                }
            }
        }
    }

    private func copyText(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #endif
        haptics?.selectionTick()
    }
}

/// Presents the share sheet or an error over whatever is on screen, the media viewer included.
@MainActor
enum ThreadMediaSharePresenter {
    static func share(_ file: URL, completion: @escaping @MainActor (Bool) -> Void = { _ in }) {
        present(file) { completion($0 == .completed) }
    }

    /// The share sheet and how it ended.
    static func present(_ file: URL, completion: @escaping @MainActor (ThreadMediaShareOutcome) -> Void) {
        present(file, waitedForClosingModal: false, completion: completion)
    }

    private static func present(_ file: URL, waitedForClosingModal: Bool,
                                completion: @escaping @MainActor (ThreadMediaShareOutcome) -> Void) {
        #if canImport(UIKit)
        // A controller whose view left its window presents nothing and never calls back.
        guard let top = topController(), top.viewIfLoaded?.window != nil else {
            // Nothing to present on: the copy is not needed.
            ThreadMediaShare.discard(file)
            completion(.unavailable)
            return
        }
        // A modal still closing over `top` blocks presentation; UIKit would drop the sheet and never call back. Wait for that
        // transition once, then fail closed (#6703 fix-check P2).
        if let closing = top.presentedViewController, closing.isBeingDismissed {
            guard !waitedForClosingModal else {
                ThreadMediaShare.discard(file)
                completion(.unavailable)
                return
            }
            let retry: @MainActor () -> Void = { present(file, waitedForClosingModal: true, completion: completion) }
            if let transition = closing.transitionCoordinator {
                transition.animate(alongsideTransition: nil) { _ in Task { @MainActor in retry() } }
            } else {
                Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(400))
                    retry()
                }
            }
            return
        }
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        // Some share extensions and AirDrop report twice.
        let answer = SingleAnswer<ThreadMediaShareOutcome> { outcome in
            ThreadMediaShare.discard(file)
            completion(outcome)
        }
        sheet.completionWithItemsHandler = { @Sendable _, completed, _, error in
            let outcome: ThreadMediaShareOutcome = error.map { .failed($0.localizedDescription) } ?? (completed ? .completed : .dismissed)
            Task { @MainActor in answer(outcome) }
        }
        sheet.popoverPresentationController?.sourceView = top.view
        sheet.popoverPresentationController?.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.minY + 60, width: 1, height: 1)
        top.present(sheet, animated: true)
        #else
        ThreadMediaShare.discard(file)
        completion(.unavailable)
        #endif
    }

    static func shareOutcome(
        _ file: URL,
        present: @MainActor (URL, @escaping @MainActor (ThreadMediaShareOutcome) -> Void) -> Void = { present($0, completion: $1) }
    ) async -> ThreadMediaShareOutcome {
        await withCheckedContinuation { continuation in
            let answer = SingleAnswer<ThreadMediaShareOutcome> { continuation.resume(returning: $0) }
            present(file) { answer($0) }
        }
    }

    static func shareResult(
        _ file: URL,
        present: @MainActor (URL, @escaping @MainActor (Bool) -> Void) -> Void = { share($0, completion: $1) }
    ) async -> Bool {
        await withCheckedContinuation { continuation in
            let answer = SingleAnswer<Bool> { continuation.resume(returning: $0) }
            present(file) { answer($0) }
        }
    }

    static func alert(title: String, message: String) {
        #if canImport(UIKit)
        guard let top = topController() else { return }
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: GoatL10n.sourceText("OK"), style: .default))
        top.present(alert, animated: true)
        #endif
    }

    #if canImport(UIKit)
    private static func topController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        var top = scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController
        // A sheet that is going away cannot present; UIKit would drop the share sheet and its completion would never run
        // (#6703 independent review P1-2).
        while let presented = top?.presentedViewController, !presented.isBeingDismissed { top = presented }
        return top
    }
    #endif
}

/// How a share sheet ended.
enum ThreadMediaShareOutcome: Equatable {
    case completed, dismissed, unavailable, failed(String)

    /// An MCP app download's answer: the sheet closing answers it, shared or not; only no sheet is "not available"
    /// (RN `shareGeneratedAttachment`, `apps/mobile/src/lib/attachmentDownload.ts:343-358`; #6703 review P2-5).
    func downloadShared() throws -> Bool {
        switch self {
        case .completed, .dismissed: return true
        case .unavailable: return false
        case .failed(let message): throw ThreadMcpAppHostRefusal(message: message)
        }
    }
}
