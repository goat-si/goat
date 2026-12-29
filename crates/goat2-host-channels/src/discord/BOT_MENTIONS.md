# Discord automation questions

Set the host environment variable `GOAT_DISCORD_BOT_MENTIONS` to a comma-separated list of
`connection-id:channel-id:bot-user-id` entries and restart the host. Use the actual thread ID
for a thread. Remove entries or unset the variable and restart to disable. Configure each host
that can hold the connection. Only add trusted bots. An entry explicitly permits that bot even
in linked mode, subject to the existing guild and channel scope.

Send a fresh text message starting with a resolved direct mention followed by a question.
Replies, attachments, webhooks, DMs and slash commands are excluded. Each sender has a separate
unlinked conversation in that channel with approval required. The channel accepts one automation
question per 30 seconds and each sender one per minute. Another admitted human message in the
channel is required before any bot can ask again. These limits survive gateway reconnects but
reset on host restart or failover. Committed message IDs use the existing Discord dedup store.
