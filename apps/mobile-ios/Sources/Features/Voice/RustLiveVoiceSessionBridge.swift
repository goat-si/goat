import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum RustLiveVoiceState: String, Sendable, Equatable {
    case idle, connecting, listening, thinking, speaking, interrupted, reconnecting, ended, failed
}

public struct RustLiveVoiceByokProviderMeta: Sendable, Equatable {
    public let slug: String
    public let label: String
    public let officialHost: String
    public let authHeaderName: String
    public let usesBearerPrefix: Bool
}

public struct RustLiveVoiceByokCatalog: Sendable, Equatable {
    public let consumerOauthProxyingAllowed: Bool
    public let providers: [RustLiveVoiceByokProviderMeta]
}

public struct RustLiveVoiceTransitionOutcome: Sendable, Equatable {
    public let state: RustLiveVoiceState
    public let teardownMicrophone: Bool
    public let cutLocalAudio: Bool
    public let payloadJSON: String
}

/// Thin Swift bridge over Rust `LiveVoiceSessionHandle`
/// (`crates/goat2-client-ffi/src/domains_parity_ffi/live_voice.rs`).
/// Routes Live Voice v2 session transitions, BYOK provider catalog, strict auth-guard key validation,
/// official provider URL validation, route normalization, and HTTP request/response codecs through Rust.
public final class RustLiveVoiceSessionBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.LiveVoiceSessionHandle
    #else
    private let lock = NSLock()
    private var stateValue: RustLiveVoiceState = .idle
    private var rev: Int64 = 0
    #endif
    public let environmentID: String

    public init(environmentID: String) {
        self.environmentID = environmentID
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.LiveVoiceSessionHandle(environmentId: environmentID)
        #endif
    }

    public var schemaVersion: Int32 {
        #if canImport(GoatClientCore)
        return handle.schemaVersion()
        #else
        return 1
        #endif
    }

    public var currentState: RustLiveVoiceState {
        #if canImport(GoatClientCore)
        guard let s = try? handle.state() else { return .idle }
        return Self.fromFfiState(s)
        #else
        return lock.withLock { stateValue }
        #endif
    }

    public var revision: Int64 {
        #if canImport(GoatClientCore)
        return (try? handle.revision()) ?? 0
        #else
        return lock.withLock { rev }
        #endif
    }

    public func byokProviderCatalog() -> RustLiveVoiceByokCatalog {
        #if canImport(GoatClientCore)
        if let env = try? handle.byokProviderCatalogJson(),
           let root = LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson),
           let rawList = root["providers"] as? [[String: Any]] {
            let parsed = rawList.compactMap { item -> RustLiveVoiceByokProviderMeta? in
                guard let slug = item["slug"] as? String,
                      let label = item["label"] as? String,
                      let host = item["officialHost"] as? String,
                      let header = item["authHeaderName"] as? String else { return nil }
                return RustLiveVoiceByokProviderMeta(
                    slug: slug, label: label, officialHost: host, authHeaderName: header,
                    usesBearerPrefix: (item["usesBearerPrefix"] as? Bool) ?? false
                )
            }
            return RustLiveVoiceByokCatalog(
                consumerOauthProxyingAllowed: (root["consumerOauthProxyingAllowed"] as? Bool) ?? false,
                providers: parsed
            )
        }
        #endif
        return RustLiveVoiceByokCatalog(
            consumerOauthProxyingAllowed: false,
            providers: [
                RustLiveVoiceByokProviderMeta(slug: "elevenlabs", label: "ElevenLabs", officialHost: "api.elevenlabs.io", authHeaderName: "xi-api-key", usesBearerPrefix: false),
                RustLiveVoiceByokProviderMeta(slug: "openai", label: "OpenAI", officialHost: "api.openai.com", authHeaderName: "authorization", usesBearerPrefix: true),
                RustLiveVoiceByokProviderMeta(slug: "gemini", label: "Gemini", officialHost: "generativelanguage.googleapis.com", authHeaderName: "x-goog-api-key", usesBearerPrefix: false),
                RustLiveVoiceByokProviderMeta(slug: "xai", label: "Grok (xAI)", officialHost: "api.x.ai", authHeaderName: "authorization", usesBearerPrefix: true),
            ]
        )
    }

    /// Ephemerally validates a BYOK API key against Rust auth-guard rules (rejects consumer OAuth JWTs,
    /// malformed/short keys, and whitespace) without storing or echoing the plaintext secret.
    public func validateByokKey(
        provider: LiveVoiceByokProvider,
        rawApiKey: String
    ) throws -> RustLiveVoiceByokProviderMeta {
        #if canImport(GoatClientCore)
        do {
            let env = try handle.validateByokKeyJson(provider: provider.rawValue, rawApiKey: rawApiKey)
            guard let root = LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson),
                  let host = root["officialHost"] as? String,
                  let header = root["authHeaderName"] as? String else {
                throw LiveVoiceV2Error.invalidPayload("BYOK key validation failed.")
            }
            return RustLiveVoiceByokProviderMeta(
                slug: provider.rawValue,
                label: (root["label"] as? String) ?? provider.displayName,
                officialHost: host,
                authHeaderName: header,
                usesBearerPrefix: (root["usesBearerPrefix"] as? Bool) ?? false
            )
        } catch let liveErr as LiveVoiceV2Error {
            throw liveErr
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        } catch {
            throw LiveVoiceV2Error.invalidPayload(GoatL10n.sourceText("Invalid API key for \(provider.displayName)."))
        }
        #else
        let trimmed = rawApiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 20, trimmed.count <= 512,
              !trimmed.contains(where: \.isWhitespace) else {
            throw LiveVoiceV2Error.invalidPayload("Enter a valid explicit API key (20-512 chars).")
        }
        let segments = trimmed.split(separator: ".")
        if segments.count == 3, trimmed.hasPrefix("eyJ") {
            throw LiveVoiceV2Error.unsafeAuthPolicy
        }
        guard let meta = byokProviderCatalog().providers.first(where: { $0.slug == provider.rawValue }) else {
            throw LiveVoiceV2Error.invalidPayload("Unknown BYOK provider.")
        }
        return meta
        #endif
    }

    /// Validates that `url` strictly targets `provider`'s pinned official HTTPS/WSS host.
    public func validateProviderURL(provider: LiveVoiceByokProvider, url: String) throws -> String {
        #if canImport(GoatClientCore)
        do {
            let env = try handle.validateProviderUrlJson(provider: provider.rawValue, url: url)
            if let root = LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson),
               let normalized = root["normalizedUrl"] as? String {
                return normalized
            }
            return url
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        } catch {
            throw LiveVoiceV2Error.invalidPayload("URL must target the official \(provider.displayName) host.")
        }
        #else
        guard let comps = URLComponents(string: url),
              let scheme = comps.scheme?.lowercased(), (scheme == "https" || scheme == "wss"),
              let host = comps.host?.lowercased(),
              let expected = byokProviderCatalog().providers.first(where: { $0.slug == provider.rawValue })?.officialHost,
              host == expected, comps.user == nil, comps.password == nil else {
            throw LiveVoiceV2Error.invalidPayload("URL must target the official \(provider.displayName) host.")
        }
        return url
        #endif
    }

    public func normalizeLiveV2RoutePath(_ path: String) throws -> String {
        #if canImport(GoatClientCore)
        do {
            let req = LiveGoatCoreClientProjections.encodeJSON(["kind": "normalize_route", "path": path])
            let env = try handle.buildVoiceHttpRequestJson(requestJson: req)
            if let root = LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson),
               let normalized = root["path"] as? String {
                return normalized
            }
            return path
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("/") else { throw LiveVoiceV2Error.invalidPayload("Route path must start with '/'.") }
        return trimmed.replacingOccurrences(of: "/api/voice/live-v2/", with: "/api/speech/live/v2/")
        #endif
    }

    public func parseVoiceHttpResponseJSON(kind: String, statusCode: Int, bodyJSON: String) throws -> [String: Any]? {
        #if canImport(GoatClientCore)
        do {
            let env = try handle.parseVoiceHttpResponseJson(
                kind: kind,
                statusCode: Int32(clamping: statusCode),
                bodyJson: bodyJSON
            )
            return LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson)
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        return LiveGoatCoreClientProjections.parseJSONObject(bodyJSON)
        #endif
    }

    public func buildByokRequestJSON(command: [String: Any]) throws -> [String: Any]? {
        #if canImport(GoatClientCore)
        do {
            let env = try handle.buildByokRequestJson(requestJson: LiveGoatCoreClientProjections.encodeJSON(command))
            return LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson)
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        return command
        #endif
    }

    public func buildVoiceHttpRequestJSON(command: [String: Any]) throws -> [String: Any]? {
        #if canImport(GoatClientCore)
        do {
            let env = try handle.buildVoiceHttpRequestJson(requestJson: LiveGoatCoreClientProjections.encodeJSON(command))
            return LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson)
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        return command
        #endif
    }

    // MARK: - Session State Machine

    public func beginConnect(targetRef: String, provider: LiveVoiceByokProvider? = nil, voice: String? = nil, model: String? = nil) throws {
        #if canImport(GoatClientCore)
        var event: [String: Any] = ["type": "begin_connect", "targetRef": targetRef]
        if let provider { event["provider"] = provider.rawValue }
        if let voice, !voice.isEmpty { event["voice"] = voice }
        if let model, !model.isEmpty { event["model"] = model }
        do {
            _ = try handle.dispatchEventJson(eventJson: LiveGoatCoreClientProjections.encodeJSON(event))
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        lock.withLock { stateValue = .connecting; rev &+= 1 }
        #endif
    }

    public func applySessionStarted(_ started: LiveVoiceV2Started) throws {
        #if canImport(GoatClientCore)
        let event: [String: Any] = [
            "type": "session_started",
            "started": [
                "sessionId": started.sessionID,
                "epoch": started.epoch,
                "scopeRevision": Int(started.scopeRevision),
                "acceptedFeatures": [
                    "canType": started.acceptedFeatures.canType,
                    "canSaveSummary": started.acceptedFeatures.canSaveSummary,
                    "workScopes": started.acceptedFeatures.workScopes.map(\.rawValue),
                    "playbackFeedback": started.acceptedFeatures.playbackFeedback,
                    "observations": started.acceptedFeatures.observations.map(\.rawValue),
                ],
                "media": Self.encodeMedia(started.media),
                "expiresAt": Int64(min(started.expiresAt, UInt64(Int64.max))),
            ] as [String: Any],
        ]
        do {
            _ = try handle.dispatchEventJson(eventJson: LiveGoatCoreClientProjections.encodeJSON(event))
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        lock.withLock { rev &+= 1 }
        #endif
    }

    public func markMediaConnected() throws {
        #if canImport(GoatClientCore)
        do {
            _ = try handle.dispatchEventJson(eventJson: #"{"type":"media_connected"}"#)
        } catch let ffiError as GoatClientCore.FfiLiveVoiceError {
            throw Self.mapFfiError(ffiError)
        }
        #else
        lock.withLock { stateValue = .listening; rev &+= 1 }
        #endif
    }

    @discardableResult
    public func ingestServerFrame(rawJSON: String, nowMs: Int64) -> RustLiveVoiceTransitionOutcome? {
        #if canImport(GoatClientCore)
        guard let env = try? handle.ingestServerFrame(rawJson: rawJSON, nowMs: nowMs) else { return nil }
        return Self.outcome(from: env)
        #else
        lock.withLock { rev &+= 1 }
        return nil
        #endif
    }

    @discardableResult
    public func triggerBargeIn(reason: String?) -> RustLiveVoiceTransitionOutcome {
        #if canImport(GoatClientCore)
        if let env = try? handle.triggerBargeIn(reason: reason) { return Self.outcome(from: env) }
        return RustLiveVoiceTransitionOutcome(state: currentState, teardownMicrophone: false, cutLocalAudio: true, payloadJSON: "{}")
        #else
        lock.withLock { stateValue = .interrupted; rev &+= 1 }
        return RustLiveVoiceTransitionOutcome(state: .interrupted, teardownMicrophone: false, cutLocalAudio: true, payloadJSON: "{}")
        #endif
    }

    @discardableResult
    public func setMuted(_ muted: Bool) -> RustLiveVoiceTransitionOutcome {
        #if canImport(GoatClientCore)
        if let env = try? handle.setMuted(muted: muted) { return Self.outcome(from: env) }
        return RustLiveVoiceTransitionOutcome(state: currentState, teardownMicrophone: false, cutLocalAudio: false, payloadJSON: "{}")
        #else
        let s = lock.withLock { rev &+= 1; return stateValue }
        return RustLiveVoiceTransitionOutcome(state: s, teardownMicrophone: false, cutLocalAudio: false, payloadJSON: "{}")
        #endif
    }

    @discardableResult
    public func endSession(reason: String?) -> RustLiveVoiceTransitionOutcome {
        #if canImport(GoatClientCore)
        if let env = try? handle.endSession(reason: reason) { return Self.outcome(from: env) }
        return RustLiveVoiceTransitionOutcome(state: .ended, teardownMicrophone: true, cutLocalAudio: true, payloadJSON: "{}")
        #else
        lock.withLock { stateValue = .ended; rev &+= 1 }
        return RustLiveVoiceTransitionOutcome(state: .ended, teardownMicrophone: true, cutLocalAudio: true, payloadJSON: "{}")
        #endif
    }

    @discardableResult
    public func onAppBackgrounded() -> RustLiveVoiceTransitionOutcome {
        #if canImport(GoatClientCore)
        if let env = try? handle.onAppBackgrounded() { return Self.outcome(from: env) }
        return RustLiveVoiceTransitionOutcome(state: .ended, teardownMicrophone: true, cutLocalAudio: true, payloadJSON: #"{"micActive":false}"#)
        #else
        lock.withLock { stateValue = .ended; rev &+= 1 }
        return RustLiveVoiceTransitionOutcome(state: .ended, teardownMicrophone: true, cutLocalAudio: true, payloadJSON: #"{"micActive":false}"#)
        #endif
    }

    @discardableResult
    public func onAppInactive() -> RustLiveVoiceTransitionOutcome {
        #if canImport(GoatClientCore)
        if let env = try? handle.onAppInactive() { return Self.outcome(from: env) }
        return RustLiveVoiceTransitionOutcome(state: .ended, teardownMicrophone: true, cutLocalAudio: true, payloadJSON: #"{"micActive":false}"#)
        #else
        lock.withLock { stateValue = .ended; rev &+= 1 }
        return RustLiveVoiceTransitionOutcome(state: .ended, teardownMicrophone: true, cutLocalAudio: true, payloadJSON: #"{"micActive":false}"#)
        #endif
    }

    public func snapshotJSON() -> String {
        #if canImport(GoatClientCore)
        return (try? handle.snapshotJson().payloadJson) ?? "{}"
        #else
        return #"{"schemaVersion":1,"state":"\#(currentState.rawValue)"}"#
        #endif
    }

    #if canImport(GoatClientCore)
    private static func mapFfiError(_ error: GoatClientCore.FfiLiveVoiceError) -> LiveVoiceV2Error {
        switch error {
        case .AuthRejected(let code, let reason):
            return code == "consumer_oauth_forbidden" ? .unsafeAuthPolicy : .invalidPayload(reason)
        case .InvalidInput(_, let reason):
            return .invalidPayload(reason)
        case .InvalidTransition(_, _, let reason):
            return .invalidPayload(reason)
        case .ProtocolError(_, let reason):
            return .invalidPayload(reason)
        case .Serialization(let reason):
            return .invalidPayload(reason)
        case .Poisoned:
            return .invalidPayload("Live Voice session state unavailable.")
        }
    }

    private static func fromFfiState(_ s: GoatClientCore.FfiLiveVoiceState) -> RustLiveVoiceState {
        switch s {
        case .idle: return .idle; case .connecting: return .connecting; case .listening: return .listening
        case .thinking: return .thinking; case .speaking: return .speaking; case .interrupted: return .interrupted
        case .reconnecting: return .reconnecting; case .ended: return .ended; case .failed: return .failed
        }
    }

    private static func outcome(from env: GoatClientCore.FfiLiveVoiceEnvelope) -> RustLiveVoiceTransitionOutcome {
        RustLiveVoiceTransitionOutcome(
            state: fromFfiState(env.state),
            teardownMicrophone: env.payloadJson.contains("teardown_microphone"),
            cutLocalAudio: env.payloadJson.contains("cut_local_audio"),
            payloadJSON: env.payloadJson
        )
    }

    private static func encodeMedia(_ media: LiveVoiceV2Media) -> [String: Any] {
        switch media {
        case .codexWebrtc(let a): return ["kind": "codex_webrtc", "answer": a]
        case .openaiWebrtc(let a): return ["kind": "openai_webrtc", "answer": a]
        case .geminiPcm(let f, let r): return ["kind": "gemini_pcm", "format": f.rawValue, "sampleRateHz": Int(r)]
        case .xaiPcm(let f, let r): return ["kind": "xai_pcm", "format": f.rawValue, "sampleRateHz": Int(r)]
        case .localStt(let f, let r): return ["kind": "local_stt", "format": f.rawValue, "sampleRateHz": Int(r)]
        }
    }
    #endif
}
