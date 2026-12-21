import Foundation

// RN: packages/contracts-rs/src/slackManifest.ts:27-159.
struct SettingsSlackManifest {
    enum Preset { case minimal, recommended }
    let botScopes: [String]
    let userScopes: [String]
    let yaml: String
    let createURL: URL

    init(preset: Preset, options: SettingsSlackToolOptIns) {
        var scopes = ["chat:write", "assistant:write", "im:history", "app_mentions:read"]
        if preset == .recommended {
            scopes += ["channels:history", "groups:history", "channels:read", "groups:read", "reactions:write", "files:read", "files:write", "chat:write.customize", "users:read", "users:read.email", "team:read", "im:read", "im:write", "mpim:read", "mpim:history", "chat:write.public", "channels:join"]
        }
        for scope in (options.members ? ["users:read", "users:read.email"] : []) + (options.history ? ["channels:history", "groups:history"] : []) where !scopes.contains(scope) {
            scopes.append(scope)
        }
        botScopes = scopes
        userScopes = options.search ? ["search:read"] : []
        var events = ["app_home_opened", "message.im", "app_mention", "app_context_changed", "agent_session_stopped", "agent_session_title_changed"]
        if preset == .recommended { events += ["message.channels", "message.groups"] }
        var lines = [
            "display_information:", "  name: \"GOAT 2\"", "features:", "  app_home:",
            "    messages_tab_enabled: true", "    messages_tab_read_only_enabled: false",
            "  bot_user:", "    display_name: \"GOAT 2\"", "  agent_view:",
            "    agent_description: \"Work with your local GOAT agent from Slack.\"",
            "oauth_config:", "  scopes:", "    bot:",
        ]
        lines += scopes.map { "      - \"\($0)\"" }
        if options.search { lines += ["    user:", "      - \"search:read\""] }
        lines += ["settings:", "  event_subscriptions:", "    bot_events:"]
        lines += events.map { "      - \"\($0)\"" }
        lines += ["  interactivity:", "    is_enabled: true", "  socket_mode_enabled: true", "  token_rotation_enabled: false"]
        let content = lines.joined(separator: "\n") + "\n"
        yaml = content
        var components = URLComponents(string: "https://api.slack.com/apps")!
        components.queryItems = [URLQueryItem(name: "new_app", value: "1"), URLQueryItem(name: "manifest_yaml", value: content)]
        createURL = components.url!
    }

    static func isValidChannelID(_ id: String) -> Bool {
        id.range(of: "^[CG][A-Z0-9]{8,31}$", options: .regularExpression) != nil
    }
}
