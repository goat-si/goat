import Foundation
import AppKit
import AuthenticationServices
import Dispatch

func emit(_ object: [String: Any]) {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let line = String(data: data, encoding: .utf8)
    else { exit(1) }
    FileHandle.standardOutput.write(Data((line + "\n").utf8))
}

if CommandLine.arguments.count == 2 && CommandLine.arguments[1] == "--probe" {
    emit([
        "status": "ok",
        "version": 1,
        "helper": "goat2-passkey-helper",
        "platform": "mac_os",
        "supportsAssertion": true,
        "supportsRegistration": true,
        "requiresUserPresence": true,
    ])
    exit(0)
}
if CommandLine.arguments.count != 1 {
    emit(errorEnvelope(BridgeFailure("invalid_request", "Invalid arguments")))
    exit(1)
}

final class Runner: NSObject, ASAuthorizationControllerDelegate, ASAuthorizationControllerPresentationContextProviding {
    private var ceremony: Ceremony?
    private let window: NSWindow
    private var controller: ASAuthorizationController?
    private var timer: DispatchSourceTimer?
    private var signals: [DispatchSourceSignal] = []
    private var finished = false

    override init() {
        self.window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1, height: 1),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        super.init()
    }

    func installSignalHandlers() {
        for signalNumber in [SIGTERM, SIGINT] {
            signal(signalNumber, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: signalNumber, queue: .main)
            source.setEventHandler { [weak self] in
                self?.cancel(BridgeFailure("user_cancelled", "Passkey ceremony was cancelled"))
            }
            source.resume()
            signals.append(source)
        }
    }

    func finish(_ result: [String: Any], exitCode: Int32 = 0) {
        guard !finished else { return }
        finished = true
        timer?.cancel()
        emit(result)
        exit(exitCode)
    }

    func cancel(_ failure: BridgeFailure) {
        guard !finished else { return }
        finished = true
        timer?.cancel()
        controller?.cancel()
        emit(errorEnvelope(failure))
        exit(0)
    }

    func start(_ ceremony: Ceremony) {
        guard !finished else { return }
        self.ceremony = ceremony
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now() + .milliseconds(ceremony.timeout))
        timer.setEventHandler { [weak self] in
            self?.cancel(BridgeFailure("timed_out", "Passkey ceremony timed out"))
        }
        timer.resume()
        self.timer = timer

        let provider = ASAuthorizationPlatformPublicKeyCredentialProvider(
            relyingPartyIdentifier: ceremony.rpId
        )
        let verification: ASAuthorizationPublicKeyCredentialUserVerificationPreference
        switch ceremony.request["userVerification"] as? String {
        case "required": verification = .required
        case "discouraged": verification = .discouraged
        default: verification = .preferred
        }

        let request: ASAuthorizationRequest
        if ceremony.operation == "assert" {
            let assertion = provider.createCredentialAssertionRequest(challenge: ceremony.challenge)
            assertion.userVerificationPreference = verification
            assertion.allowedCredentials = (ceremony.request["allowCredentialIdsB64url"] as? [String] ?? [])
                .compactMap { decode64($0, min: 1, max: 1024) }
                .map { ASAuthorizationPlatformPublicKeyCredentialDescriptor(credentialID: $0) }
            request = assertion
        } else {
            let registration = provider.createCredentialRegistrationRequest(
                challenge: ceremony.challenge,
                name: ceremony.request["userName"] as! String,
                userID: decode64(ceremony.request["userIdB64url"], min: 1, max: 64)!
            )
            registration.displayName = ceremony.request["userDisplayName"] as? String
            registration.userVerificationPreference = verification
            switch ceremony.request["attestation"] as? String {
            case "direct": registration.attestationPreference = .direct
            case "indirect": registration.attestationPreference = .indirect
            default: registration.attestationPreference = .none
            }
            request = registration
        }

        let controller = ASAuthorizationController(authorizationRequests: [request])
        controller.delegate = self
        controller.presentationContextProvider = self
        self.controller = controller
        controller.performRequests()
    }

    func presentationAnchor(for controller: ASAuthorizationController) -> ASPresentationAnchor {
        window
    }

    func authorizationController(controller: ASAuthorizationController, didCompleteWithError error: Error) {
        finish(errorEnvelope(mapAuthorizationError(error as NSError)))
    }

    func authorizationController(
        controller: ASAuthorizationController,
        didCompleteWithAuthorization authorization: ASAuthorization
    ) {
        guard let ceremony = self.ceremony else {
            finish(errorEnvelope(BridgeFailure("bridge_error", "Unexpected authorization response")))
            return
        }
        let response: [String: Any]
        let clientData: Data
        let operation: String
        if let a = authorization.credential as? ASAuthorizationPlatformPublicKeyCredentialAssertion {
            let allowed = ceremony.request["allowCredentialIdsB64url"] as? [String] ?? []
            if !verifyAllowedCredential(a.credentialID, allowedB64url: allowed) {
                finish(errorEnvelope(BridgeFailure("credential_not_found", "Returned credential is not in allow list")))
                return
            }
            clientData = a.rawClientDataJSON
            operation = "assertion"
            response = [
                "credentialIdB64url": encode64(a.credentialID),
                "clientDataJsonB64url": encode64(clientData),
                "authenticatorDataB64url": encode64(a.rawAuthenticatorData),
                "signatureB64url": encode64(a.signature),
                "userHandleB64url": a.userID.isEmpty ? NSNull() : encode64(a.userID),
            ]
        } else if let r = authorization.credential as? ASAuthorizationPlatformPublicKeyCredentialRegistration,
            let attestation = r.rawAttestationObject
        {
            clientData = r.rawClientDataJSON
            operation = "registration"
            response = [
                "credentialIdB64url": encode64(r.credentialID),
                "clientDataJsonB64url": encode64(clientData),
                "attestationObjectB64url": encode64(attestation),
                "transports": [String](),
            ]
        } else {
            finish(errorEnvelope(BridgeFailure("bridge_error", "Unexpected authorization response")))
            return
        }

        let expectedOperation = ceremony.operation == "assert" ? "assertion" : "registration"
        // Do not claim a browser origin unless macOS actually signed that origin, type, and challenge into clientDataJSON.
        guard
            operation == expectedOperation,
            verifyClientDataJson(
                clientData,
                expectedOperation: ceremony.operation,
                expectedOrigin: ceremony.origin,
                expectedChallenge: ceremony.challenge
            )
        else {
            finish(errorEnvelope(BridgeFailure("origin_rp_id_mismatch", "macOS credential origin does not match the request")))
            return
        }
        finish([
            "status": "ok",
            "version": 1,
            "payload": ["operation": operation, "version": 1, "response": response],
        ])
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let runner = Runner()
runner.installSignalHandlers()

// Read a single line on a background queue without accepting unbounded input so SIGTERM/SIGINT
// cancellation stays responsive both before and during the macOS AuthenticationServices ceremony.
DispatchQueue.global(qos: .userInitiated).async {
    var input = Data()
    while input.count <= 65536 {
        let byte = FileHandle.standardInput.readData(ofLength: 1)
        if byte.isEmpty || byte[0] == 10 { break }
        input.append(byte)
    }
    DispatchQueue.main.async {
        do {
            let request = try parseRequest(input)
            runner.start(request)
        } catch let failure as BridgeFailure {
            runner.finish(errorEnvelope(failure), exitCode: 1)
        } catch {
            runner.finish(errorEnvelope(BridgeFailure("invalid_request", "Invalid request")), exitCode: 1)
        }
    }
}

app.run()
