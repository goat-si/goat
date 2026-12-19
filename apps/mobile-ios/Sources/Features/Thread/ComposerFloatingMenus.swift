import SwiftUI

extension View {
    /// RN ComposerPopoverAnchor (ComposerPopoverAnchor.tsx:16-23): the trigger menus ('@', '/') float above the
    /// composer, out of its layout. Opening one never makes the composer taller, so the thread column never has to
    /// find room for it and the composer stays above the keyboard (pass 11 P11T-05).
    func composerFloatingMenus<Menus: View>(spacing: CGFloat = 8, @ViewBuilder _ menus: () -> Menus) -> some View {
        overlay(alignment: .top) {
            VStack(alignment: .leading, spacing: spacing) { menus() }
                .fixedSize(horizontal: false, vertical: true)
                .threadFeedTapExcluded()
                .alignmentGuide(.top) { dimensions in dimensions[.bottom] + spacing }
        }
    }
}
