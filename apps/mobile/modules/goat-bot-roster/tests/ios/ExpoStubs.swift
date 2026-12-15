import UIKit

// Expo stand-ins for the harness: the module file is not compiled here.
public final class AppContext {}
open class ExpoView: UIView {
  /// What the view asked Yoga for (ExpoFabricViewObjC setStyleSize:height:).
  var styleSizeRequests: [(NSNumber?, NSNumber?)] = []
  public required init(appContext: AppContext? = nil) { super.init(frame: .zero) }
  @available(*, unavailable)
  public required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }
  func setStyleSize(_ width: NSNumber?, height: NSNumber?) { styleSizeRequests.append((width, height)) }
}
final class EventDispatcher {
  var sent: [[String: Any]] = []
  func callAsFunction(_ payload: [String: Any]) { sent.append(payload) }
}
