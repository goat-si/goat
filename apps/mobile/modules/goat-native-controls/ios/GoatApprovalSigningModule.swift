import ExpoModulesCore
import Foundation

/// GoatApprovalSigning: the QR approval signing key for JS (features/qr-approval/biometricGate.ts), with the function
/// names, results and error codes the Go-linked GoatPen module had (mobile Pen L3-A moved it here; ApprovalSigningKeys).
public final class GoatApprovalSigningModule: Module {
  private let queue = DispatchQueue(label: "si.goat.mobile.approval", qos: .utility, attributes: .concurrent)

  public func definition() -> ModuleDefinition {
    Name("GoatApprovalSigning")

    AsyncFunction("getApprovalSigningKeyStatus") { (promise: Promise) in
      self.queue.async { promise.resolve(ApprovalSigningKeys.shared.status()) }
    }
    AsyncFunction("provisionApprovalSigningKey") { (_: String, promise: Promise) in
      self.queue.async {
        do {
          promise.resolve(try ApprovalSigningKeys.shared.provision())
        } catch let error as ApprovalSigningError {
          promise.reject(error.code, error.message)
        } catch {
          promise.reject("ERR_BIOMETRIC_PROVISION", error.localizedDescription)
        }
      }
    }
    AsyncFunction("signApprovalTranscript") { (transcriptBase64Url: String, reason: String, promise: Promise) in
      self.queue.async {
        let transcript: Data
        do {
          transcript = try ApprovalSigningKeys.decodeKey(transcriptBase64Url)
        } catch {
          promise.reject("ERR_INVALID_TRANSCRIPT", "Invalid base64url transcript")
          return
        }
        ApprovalSigningKeys.shared.sign(transcript: transcript, reason: reason, queue: self.queue) { result in
          switch result {
          case .success(let value): promise.resolve(value)
          case .failure(let error): promise.reject(error.code, error.message)
          }
        }
      }
    }
    AsyncFunction("resetApprovalSigningKey") { (promise: Promise) in
      self.queue.async {
        ApprovalSigningKeys.shared.reset()
        promise.resolve(nil)
      }
    }
  }
}
