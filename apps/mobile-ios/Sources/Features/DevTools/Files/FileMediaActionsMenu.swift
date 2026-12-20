import SwiftUI

/// RN `MediaActionsMenu` (`components/MediaActionsMenu.tsx:19-42`): touch and hold a previewed image or video for its
/// media actions. Without actions the content stands alone, as RN returns its children.
enum FileMediaActionsMenu {
    /// RN `WorkspaceFileImagePreview.tsx:37-39`: the hint only while there is something to hold for.
    @MainActor static func accessibilityHint(for actions: FileMediaActionsModel?) -> String? {
        (actions?.actions.isEmpty == false) ? "Touch and hold for media actions" : nil
    }
}

extension View {
    func fileMediaActionsMenu(_ actions: FileMediaActionsModel?) -> some View {
        modifier(FileMediaActionsMenuModifier(actions: actions))
    }
}

private struct FileMediaActionsMenuModifier: ViewModifier {
    let actions: FileMediaActionsModel?

    @ViewBuilder
    func body(content: Content) -> some View {
        if let actions, !actions.actions.isEmpty {
            content.contextMenu {
                ForEach(actions.actions) { action in
                    Button {
                        actions.start(action)
                    } label: {
                        Label(action.title, systemImage: action.systemImage)
                    }
                    .disabled(action.isDisabled)
                }
            }
        } else {
            content
        }
    }
}
