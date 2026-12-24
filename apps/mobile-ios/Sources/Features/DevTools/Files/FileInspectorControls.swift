import SwiftUI

/// RN `FileHeader` (`ThreadFilesHeaders.tsx:96-118`) when the layout has a files inspector (iPad split view): Return to
/// chat replaces the back button, and `sidebar.right` shows or hides the file navigator. The shell passes these once it
/// mounts `ThreadFileNavigatorPane` in its inspector column; without them the file screen keeps its usual chrome.
struct FileInspectorControls {
    let isNavigatorVisible: Bool
    let toggleNavigator: () -> Void
    let returnToThread: () -> Void

    static var returnToChatLabel: String { GoatL10n.sourceText("Return to chat") }

    static func navigatorLabel(visible: Bool) -> String {
        visible ? GoatL10n.sourceText("Hide file navigator") : GoatL10n.sourceText("Show file navigator")
    }
}

private struct FileInspectorToolbar: ViewModifier {
    let controls: FileInspectorControls?
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        if let controls {
            content
                #if os(iOS)
                .navigationBarBackButtonHidden(true)
                #endif
                .toolbar {
                    ToolbarItem(placement: .navigation) {
                        Button(action: controls.returnToThread) { Image(systemName: "chevron.left") }
                            .accessibilityLabel(FileInspectorControls.returnToChatLabel)
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button(action: controls.toggleNavigator) {
                            Image(systemName: "sidebar.right")
                                .foregroundStyle(controls.isNavigatorVisible ? palette.focus.color : palette.foreground.color)
                        }
                        .accessibilityLabel(FileInspectorControls.navigatorLabel(visible: controls.isNavigatorVisible))
                        .accessibilityAddTraits(controls.isNavigatorVisible ? .isSelected : [])
                    }
                }
        } else {
            content
        }
    }
}

extension View {
    func fileInspectorControls(_ controls: FileInspectorControls?) -> some View {
        modifier(FileInspectorToolbar(controls: controls))
    }
}
