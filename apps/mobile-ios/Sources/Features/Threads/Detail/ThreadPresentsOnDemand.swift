import SwiftUI

/// Something that is presented only now and then, such as a dialog or a picture. SwiftUI collects what each view on screen could present
/// with every update of the feed. A long thread had hundreds of these. This one joins the view when it is first needed. It stands
/// behind the view and is as large as it, so a popover still points there.
struct ThreadPresentsOnDemand<Presenter: View>: ViewModifier {
    let isPresented: Bool
    @ViewBuilder let presenter: () -> Presenter
    @State private var wasPresented = false

    func body(content: Content) -> some View {
        content.background {
            if isPresented || wasPresented {
                presenter()
                    .accessibilityHidden(true)
                    .onAppear { wasPresented = true }
            }
        }
    }
}
