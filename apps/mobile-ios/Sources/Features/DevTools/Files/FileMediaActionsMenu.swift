import SwiftUI

/// RN `MediaActionsMenu` (`components/MediaActionsMenu.tsx:19-42`): touch and hold a previewed image or video for its
/// media actions. Without actions the content stands alone, as RN returns its children.
enum FileMediaActionsMenu {
    @MainActor static func title(for action: FileMediaAction, model: FileMediaActionsModel, locale: Locale) -> String {
        switch action.id {
        case .copyFullPath: return GoatL10n.sourceText("Copy full path", locale: locale)
        case .copyRelativePath: return GoatL10n.sourceText("Copy relative path", locale: locale)
        case .copyImage:
            return model.isCopying ? GoatL10n.sourceText("Copying image…", locale: locale) : GoatL10n.sourceText("Copy image", locale: locale)
        case .save:
            return model.isSharing ? GoatL10n.sourceText("Opening share sheet…", locale: locale) : GoatL10n.sourceText("Save or share", locale: locale)
        }
    }

    /// RN `WorkspaceFileImagePreview.tsx:37-39`: the hint only while there is something to hold for.
    @MainActor static func accessibilityHint(for actions: FileMediaActionsModel?, locale: Locale? = nil) -> String? {
        (actions?.actions.isEmpty == false) ? GoatL10n.sourceText("Touch and hold for media actions", locale: locale) : nil
    }
}

extension View {
    func fileMediaActionsMenu(_ actions: FileMediaActionsModel?) -> some View {
        modifier(FileMediaActionsMenuModifier(actions: actions))
    }
}

private struct FileMediaActionsMenuModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let actions: FileMediaActionsModel?

    @ViewBuilder
    func body(content: Content) -> some View {
        if let actions, !actions.actions.isEmpty {
            content.contextMenu {
                ForEach(actions.actions) { action in
                    Button {
                        actions.start(action)
                    } label: {
                        Label(FileMediaActionsMenu.title(for: action, model: actions, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), systemImage: action.systemImage)
                    }
                    .disabled(action.isDisabled)
                }
            }
        } else {
            content
        }
    }
}
