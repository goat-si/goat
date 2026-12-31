import SwiftUI

#if os(iOS)
import UIKit

/// The bot chat's message box on the thread composer's editor: a SwiftUI `TextField` cannot take a pasted image.
struct GoatBotComposerEditor: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: GoatBotFullViewModel
    let placeholder: String
    @Binding var focusRequest: ComposerFocusRequest?
    let blurRequests: Int
    /// False while dictation owns the draft; a paste then is dropped (RN `voice.freezesEditor`).
    let takesPaste: Bool
    let onHeightChange: (CGFloat) -> Void
    let onSubmit: () -> Void

    @State private var draftOrigin = ComposerDraftOriginTracker()
    @State private var externalMutationRevision: UInt64 = 0

    var body: some View {
        ComposerTextEditor(
            text: Binding(
                get: { viewModel.shownComposerText },
                set: { next in
                    draftOrigin.recordEditorEmit(next)
                    viewModel.shownComposerText = next
                }
            ),
            placeholder: placeholder,
            textColor: UIColor(palette.foreground.color),
            placeholderColor: UIColor(palette.foregroundMuted.color),
            tintColor: UIColor(palette.focus.color),
            enterBehavior: ComposerPreferences.load().enterBehavior,
            focusRequest: focusRequest,
            onFocusApplied: { if focusRequest?.id == $0 { focusRequest = nil } },
            blurRequests: blurRequests,
            externalMutationRevision: externalMutationRevision,
            tracksExternalMutations: true,
            acceptsInput: viewModel.chatCanCompose,
            beginImagePaste: { count in
                takesPaste ? viewModel.beginImagePaste(count: count) : nil
            },
            onSubmit: { _ in
                if viewModel.canSubmit { onSubmit() }
            }
        )
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { onHeightChange($0) }
        .onChange(of: viewModel.shownComposerText) { _, next in
            // Send, a picked suggestion or dictation changed the draft: the editor takes it even mid-composition.
            if !draftOrigin.consumeEditorEmitIfMatching(next) { externalMutationRevision &+= 1 }
        }
    }
}
#endif
