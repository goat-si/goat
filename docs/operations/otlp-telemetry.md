# Telemetry export (OTLP)

`goat2-host` can send its own traces and metrics to a collector you run. It is off by default. GOAT sends nothing to
anyone unless you name an address.

## Turn it on

Set the variables where the host starts, then restart it. For the background service that is `service.env` in the data
folder. For a host the desktop app starts it is the environment the app starts with.

| Variable | Value |
|---|---|
| `GOAT2_OTLP_ENDPOINT` | The collector's base address, for example `http://127.0.0.1:4318`. GOAT adds `/v1/traces` and `/v1/metrics`. |
| `GOAT2_OTLP_HEADERS` | Optional request headers, `name=value,name=value`, values percent-encoded. For example `authorization=Bearer%20<token>`. |

- The address is https, or http for a collector on this machine. It holds no user name, password, query or fragment.
- A value GOAT cannot use turns the export off. The host log then has one warning, which names the variable and never
  its value.
- The usual `OTEL_*` variables are not read, because a shell often has them for other programs.
- The host takes both variables out of its environment at start. Agents, terminals and shells it starts do not see them.
- To turn it off, remove `GOAT2_OTLP_ENDPOINT` and restart. Without it the host has no exporter task, timer, client or
  request middleware.

## What is sent

OTLP/HTTP with JSON bodies. A redirect is not followed. A collector on this machine is reached without a proxy.

- **Traces.** One span per HTTP request to the host, which includes the MCP calls of agents, and GOAT's own internal
  spans. A request's span ends when its response starts. A span has its name, times, parent, and whether it failed. Warnings and errors inside a span are listed with
  their level and code module.
- **Metrics**, every 60 seconds:

| Name | Meaning |
|---|---|
| `goat2.host.uptime` | Seconds since the host started |
| `goat2.host.memory.resident` | Resident memory of the host process (Linux and macOS) |
| `goat2.host.log_events` | Warnings and errors, by `severity`. It includes repeated warnings the host log leaves out |
| `goat2.mcp.tool_calls` | Finished MCP tool calls, by `transport` (`builtin`, `stdio`, `http`) |
| `goat2.otlp.spans_dropped` | Spans that could not be sent |

- **Resource.** `service.name`, `service.version`, `os.type` and a random `service.instance.id` per start.

## What is never sent

Prompts, answers, log messages, tool names and arguments, MCP server names, thread and bot ids, file paths, request
addresses, headers and bodies, the machine's name, and account names. No setting changes that.

The export works from a list of allowed attributes: `http.request.method`, `http.route` (the host's own pattern, such as
`/api/threads/{id}`) and `http.response.status_code`. Each value must also have the expected shape. Anything else is
dropped and only counted. To add one, add it with its shape in `crates/goat2-host-diagnostics/src/otlp/redact.rs` and to
the test beside it.

## Limits

At most 2,048 finished spans wait. More are dropped and counted. A request takes at most 10 seconds and is tried three
times when the collector answers 429, 502, 503 or 504, or cannot be reached. When a collector stops answering, the host
log has one warning, and one more when it works again. Metrics wait while a request is tried again. At shutdown the host
tries once more, for at most two seconds.
