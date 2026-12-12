import AVFoundation
import ExpoModulesCore
import UIKit

/// Take Photo's camera on iOS. Every call resolves exactly one outcome record and never rejects or
/// raises, because an error that reaches React Native's fatal handler closes a release build:
/// - `captured` (`uri`, `width`, `height`): a JPEG in the caches folder; the caller deletes it.
/// - `canceled`, `busy` (a capture is already open), `denied` (camera access refused),
///   `unavailable` (no camera, no usage description, or access restricted by Screen Time / MDM),
///   `failed` (`message`).
///
/// The camera is presented `.overFullScreen`, so the React Native surface stays in the window while
/// it is up; UIKit shows the camera picker full screen by default, which takes that surface out of the
/// window until the camera closes.
public final class GoatCameraCaptureModule: Module {
  private var capture: GoatCameraCapture?

  public func definition() -> ModuleDefinition {
    Name("GoatCameraCapture")

    AsyncFunction("captureAsync") { (promise: Promise) in
      MainActor.assumeIsolated { self.start(promise) }
    }.runOnQueue(.main)

    OnDestroy {
      DispatchQueue.main.async {
        MainActor.assumeIsolated { self.capture?.cancel() }
      }
    }
  }

  @MainActor
  private func start(_ promise: Promise) {
    guard capture == nil else {
      return promise.resolve(GoatCameraOutcome.busy.record)
    }
    // UIImagePickerController raises NSInvalidArgumentException for a source type the device lacks
    // (the Simulator, an iPad app on a Mac), so availability is checked before .camera is ever set.
    guard UIImagePickerController.isSourceTypeAvailable(.camera) else {
      return promise.resolve(GoatCameraOutcome.unavailable.record)
    }
    // Without a usage description iOS terminates the app at the first camera access.
    guard Bundle.main.object(forInfoDictionaryKey: "NSCameraUsageDescription") is String else {
      return promise.resolve(GoatCameraOutcome.unavailable.record)
    }
    let capture = GoatCameraCapture(appContext: appContext) { [weak self] outcome in
      self?.capture = nil
      promise.resolve(outcome.record)
    }
    self.capture = capture
    capture.begin()
  }
}

enum GoatCameraOutcome: Sendable {
  case captured(uri: String, width: Int, height: Int)
  case canceled
  case busy
  case denied
  case unavailable
  case failed(String)

  var record: [String: Any] {
    switch self {
    case let .captured(uri, width, height):
      return ["status": "captured", "uri": uri, "width": width, "height": height]
    case .canceled: return ["status": "canceled"]
    case .busy: return ["status": "busy"]
    case .denied: return ["status": "denied"]
    case .unavailable: return ["status": "unavailable"]
    case let .failed(message): return ["status": "failed", "message": message]
    }
  }
}

/// One capture: asks for access, presents the camera once the screen is settled, writes the shot and
/// settles once. The module holds it until it settles; UIKit holds it only weakly as the delegate.
@MainActor
final class GoatCameraCapture: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate,
  UIAdaptivePresentationControllerDelegate
{
  /// A menu, sheet or alert still animating away gets this long (0.1 s steps) before the capture gives up.
  private static let maxPresentAttempts = 30
  private static let couldNotOpen = "The camera could not open over this screen. Try again."

  private weak var appContext: AppContext?
  private var onFinish: ((GoatCameraOutcome) -> Void)?
  private var picker: UIImagePickerController?
  private var presentAttempts = 0

  init(appContext: AppContext?, onFinish: @escaping (GoatCameraOutcome) -> Void) {
    self.appContext = appContext
    self.onFinish = onFinish
  }

  func begin() {
    switch AVCaptureDevice.authorizationStatus(for: .video) {
    case .authorized:
      present()
    case .notDetermined:
      AVCaptureDevice.requestAccess(for: .video) { granted in
        // The answer arrives on an arbitrary queue; UIKit work goes back to main.
        Task { @MainActor in
          if granted { self.present() } else { self.finish(.denied) }
        }
      }
    case .denied:
      finish(.denied)
    case .restricted:
      // Screen Time or device management: Settings cannot turn it on, so it reads as no camera.
      finish(.unavailable)
    @unknown default:
      finish(.denied)
    }
  }

  func cancel() {
    picker?.dismiss(animated: false)
    finish(.canceled)
  }

  private func present() {
    guard onFinish != nil else { return }
    if presentAttempts == 0 {
      // A focused composer would otherwise keep its keyboard above the camera.
      topPresenter()?.view.window?.endEditing(true)
    }
    let presenter = topPresenter()
    let settled = presenter.map {
      $0.transitionCoordinator == nil && !$0.isBeingPresented && !$0.isBeingDismissed
        && $0.viewIfLoaded?.window != nil
    } ?? false
    guard let presenter, settled else {
      presentAttempts += 1
      guard presentAttempts <= Self.maxPresentAttempts else {
        return finish(.failed(Self.couldNotOpen))
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
        MainActor.assumeIsolated { self.present() }
      }
      return
    }

    let picker = UIImagePickerController()
    picker.sourceType = .camera
    picker.cameraCaptureMode = .photo
    picker.allowsEditing = false
    picker.delegate = self
    picker.modalPresentationStyle = .overFullScreen
    // Over full screen the presenter keeps the status bar unless the camera captures it.
    picker.modalPresentationCapturesStatusBarAppearance = true
    picker.presentationController?.delegate = self
    self.picker = picker
    presenter.present(picker, animated: true)
    // UIKit refuses a presentation it cannot start (another one began first) without calling back;
    // the picker then has no presenter, and the capture must settle instead of reading as busy.
    DispatchQueue.main.async {
      MainActor.assumeIsolated {
        if self.picker === picker, picker.presentingViewController == nil {
          self.picker = nil
          self.finish(.failed(Self.couldNotOpen))
        }
      }
    }
  }

  private func topPresenter() -> UIViewController? {
    // Expo's lookup walks presented controllers and skips any being dismissed.
    var controller = appContext?.utilities?.currentViewController()
    while let presented = controller?.presentedViewController, !presented.isBeingDismissed {
      controller = presented
    }
    return controller
  }

  private func finish(_ outcome: GoatCameraOutcome) {
    guard let onFinish else { return }
    self.onFinish = nil
    picker = nil
    onFinish(outcome)
  }

  // MARK: - UIImagePickerControllerDelegate

  func imagePickerController(
    _ picker: UIImagePickerController,
    didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
  ) {
    let image = info[.originalImage] as? UIImage
    var outcome = GoatCameraOutcome.failed("The camera returned no photo.")
    var pending = image == nil ? 1 : 2
    // JS hears the result once the camera is gone and the file is written, so an alert it shows
    // has a screen to sit on.
    let settle = {
      pending -= 1
      if pending == 0 { self.finish(outcome) }
    }
    if let image {
      Task.detached(priority: .userInitiated) {
        let written = Self.write(image)
        await MainActor.run {
          outcome = written
          settle()
        }
      }
    }
    picker.dismiss(animated: true) { settle() }
  }

  func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
    picker.dismiss(animated: true) { self.finish(.canceled) }
  }

  // MARK: - UIAdaptivePresentationControllerDelegate

  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
    finish(.canceled)
  }

  /// The shot as a JPEG (its EXIF orientation kept for the composer's upright render); the camera's
  /// UIImage carries no location metadata.
  nonisolated private static func write(_ image: UIImage) -> GoatCameraOutcome {
    guard let data = image.jpegData(compressionQuality: 0.92) else {
      return .failed("The photo could not be saved.")
    }
    do {
      let folder = try FileManager.default
        .url(for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        .appendingPathComponent("GoatCameraCapture", isDirectory: true)
      try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
      let file = folder.appendingPathComponent(UUID().uuidString).appendingPathExtension("jpg")
      try data.write(to: file, options: [.atomic])
      return .captured(
        uri: file.absoluteString,
        width: Int((image.size.width * image.scale).rounded()),
        height: Int((image.size.height * image.scale).rounded())
      )
    } catch {
      return .failed("The photo could not be saved.")
    }
  }
}
