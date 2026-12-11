import ExpoModulesCore
import Foundation
#if canImport(WidgetKit)
import WidgetKit
#endif

/// Queries WidgetKit on a dedicated background queue so mobile skips redundant widget timeline pushes
/// when the user has not installed a widget on Home Screen or Lock Screen.
public final class GoatWidgetPresenceModule: Module {
  private let widgetPresenceQueue = DispatchQueue(label: "si.goat.widget-presence", qos: .utility)

  public func definition() -> ModuleDefinition {
    Name("GoatWidgetPresence")

    AsyncFunction("getInstalledWidgetKinds") { (promise: Promise) in
      #if canImport(WidgetKit)
      WidgetCenter.shared.getCurrentConfigurations { result in
        switch result {
        case .success(let infos):
          let kinds = Array(Set(infos.map { $0.kind })).sorted()
          promise.resolve(kinds)
        case .failure:
          // Fail open with nil so JS callers treat an unreadable WidgetKit response as unknown.
          promise.resolve(nil)
        }
      }
      #else
      promise.resolve(nil)
      #endif
    }.runOnQueue(self.widgetPresenceQueue)

    AsyncFunction("hasInstalledWidget") { (kind: String, promise: Promise) in
      #if canImport(WidgetKit)
      WidgetCenter.shared.getCurrentConfigurations { result in
        switch result {
        case .success(let infos):
          let installed = infos.contains { $0.kind == kind }
          promise.resolve(installed)
        case .failure:
          // Fail open on transient WidgetKit failure so legitimate updates are not dropped.
          promise.resolve(true)
        }
      }
      #else
      promise.resolve(true)
      #endif
    }.runOnQueue(self.widgetPresenceQueue)
  }
}
