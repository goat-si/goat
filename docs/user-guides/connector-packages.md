# Connecting Your Own Service

GOAT can turn a web service into tools for your agents without an MCP server and without running anyone's code. A file called `connector.json` describes each request. GOAT sends it, and applies the same approvals, bot access and secret handling as to every other connector.

## Ready-Made Connectors

- **Outlook, OneNote and Microsoft Teams** are in the connector catalog. You sign in with your own app registration (see below). GOAT only sends mail from a draft that you approved, and never deletes mail for good. It checks the draft again right before it sends it. A change made at that very moment in Outlook, or through GOAT on another computer, can still go out.
- **Templates** need the address of your service: `generic-rest-api-key` reads JSON with an API key, `inbound-outbound-webhook` posts signed events, `home-assistant` reads devices and runs services. The app cannot ask for the address yet. Until then, install one through the local API: `POST /api/connectors/install` with `{"presetId": "home-assistant", "config": {"baseUrl": "https://..."}}`.

GOAT only calls public `https` addresses. A Home Assistant that is only reachable at home, an address such as `192.168.1.10` and `localhost` are refused.

## Signing In to Microsoft 365

1. In Microsoft Entra, register an app and add the delegated Microsoft Graph permissions of the connector: Outlook `Mail.ReadWrite`, `Mail.Send`, `Mail.ReadWrite.Shared`, `Mail.Send.Shared`. OneNote `Notes.Read`, `Notes.Create`. Teams `Team.ReadBasic.All`, `Channel.ReadBasic.All`, `Chat.Read`, `ChatMessage.Send`, `ChannelMessage.Send`.
2. In the app's manifest, add `http://127.0.0.1/api/mcp/oauth/callback` to `publicClient.redirectUris`. The field in the portal refuses this address.
3. In GOAT, install the connector, save the app's client ID as the secret `oauth_client_id`, and sign in.

An app for one organization only also needs its tenant ID, given at install as `{"presetId": "microsoft-outlook", "config": {"tenant": "<tenant ID>"}}`. Teams works with work or school accounts only. To use a shared mailbox, name its address in your request.

## Importing a Package

A package is a `.zip` of at most 1 MiB with `connector.json` at the top. `README.md`, `LICENSE` and `icon.png` are allowed beside it, nothing else.

1. `POST /api/connectors/import` with the file shows its whole definition, with every request and all fixed values in it, and the bots that could use it right away. Nothing is installed.
2. `POST /api/connectors/import?install=<packageSha256>` with the same file installs it. The value comes from the preview.
3. Save the secret it asks for. GOAT then connects it.

Every tool that changes something asks you first. You can change that for each tool in the connector's tool list. To update a package, remove the connector and import the new one. Its secret is deleted with it.

If a package is refused, the answer names the gate: `archive`, `entries`, `manifest`, `identity`, `endpoint`, `secrets` or `commit`.

## Writing connector.json

```json
{
  "schemaVersion": 1,
  "id": "acme-tickets",
  "displayName": "Acme Tickets",
  "version": "1.0.0",
  "baseUrl": "https://api.acme.example/v2",
  "auth": { "type": "bearer", "secret": "api_key" },
  "secrets": [{ "name": "api_key", "label": "API key" }],
  "tools": [
    {
      "name": "list_tickets",
      "description": "Lists open tickets.",
      "effect": "read",
      "input": { "limit": { "type": "integer", "default": 20 } },
      "request": { "method": "GET", "path": "/tickets", "query": { "limit": "{{limit}}" } },
      "response": { "items": "$.data[*]", "fields": { "id": "$.id", "title": "$.title" } }
    },
    {
      "name": "create_ticket",
      "description": "Creates a ticket.",
      "effect": "write",
      "input": { "title": { "type": "string", "required": true } },
      "request": { "method": "POST", "path": "/tickets", "body": { "json": { "title": "{{title}}" } } }
    }
  ]
}
```

- **auth**: `none`, `bearer`, `header` (with `header`), `basic` (with `username`) or `hmac`. The secret itself is never in the file.
- **effect**: `read` runs without asking, so only use it for requests that change nothing. It needs GET and a name such as `list_`, `get_` or `search_`. `external_send` reaches other people and needs a name such as `send_message` or `publish_`. If an input says who receives it, name that input in `target`. DELETE needs `destructive`. Everything else is `write`.
- **input**: `string`, `integer`, `number`, `boolean`, `string_list` or `object`, with `required`, `default`, `enum` and the formats `email` and `path`. Every input must be used in the request.
- **placeholders**: `{{name}}` puts an input into the path, the query or the body. An optional input that is missing leaves its query parameter or field out. `{"$each": "names", "value": {"name": "{{item}}"}}` makes one entry for each item of a `string_list`.
- **request**: `queryFrom` names an `object` input whose entries become query parameters of a GET. `alternatePath` with `when` and `path` is used when that optional input is given. A body is `json` or `html`.
- **response**: JSONPath with names, indexes and `[*]`. Without it the answer is returned as it is.

A request may be 1 MiB and an answer 4 MiB, within 30 seconds. GOAT does not follow redirects, and refuses headers and parameters that turn a request into another one, such as `X-HTTP-Method-Override` and `_method`.
