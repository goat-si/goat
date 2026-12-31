# Let a Discord bot ask GOAT a question

GOAT ignores bot messages by default. With your own Discord bot token (BYOB), you can allow
a particular automation bot to ask questions in one server channel or thread. The one-click
connection handles interactions and does not receive these Gateway messages.

## Enable a sender

1. Find the GOAT connection ID, the destination channel ID and the sending bot's Discord user ID.
   For a thread, use its own channel ID. The parent channel and its threads are separate destinations.
2. Set `GOAT_DISCORD_BOT_MENTIONS` in the environment that launches the GOAT host.
   Use a comma-separated list of `connection-id:channel-id:bot-user-id` entries. For example,
   `ops:100001:200001,ops:100001:200002` allows two senders on the same connection and channel.
3. Restart the host. A desktop app must inherit this variable when it starts a new host.
   Attaching to an existing host keeps its existing policy.

The receiving bot must already have access to the server and the channel. Existing channel scope
and bot bindings still apply. An entry permits this sender even on a connection that requires
people to link their accounts. Only list bots whose questions you want GOAT to answer publicly
in that channel.

## Ask and reply

Send a new text message such as `@GOAT Did the deployment finish?` with a real Discord mention
of the receiving bot at the start. A role, quoted mention, reply notification, webhook, DM,
attachment or command does not qualify. GOAT replies in the same channel or thread. Each sending
bot has its own conversation there and gets no linked account, owner privileges or approval rights.

Run the Discord connection on the host that owns the GOAT bot. GOAT keeps these conversations
on that host because older Hubs cannot preserve their external identity. Moving the GOAT bot
does not copy the automation history or forward questions to the new host.

The bots in a channel share one question per 30 seconds. Each sender must wait at least 60 seconds.
After a bot question, the local host must accept a new message from a person in the same channel before
another bot can ask. These limits apply per connection and survive Gateway reconnects. Restarting
the host or moving to another host resets the timers and the human-message requirement.
The host keeps confirmed message IDs in the existing Discord deduplication store for 24 hours.

## Turn it off

Remove the relevant entry or unset `GOAT_DISCORD_BOT_MENTIONS` and restart each host that runs
the connection. Unsetting it disables all automation senders. You can also disable the entire
Discord connection to stop both human and bot messages. Disabling, disconnecting or removing
a connection clears its running policy. To allow bots again, check the launch environment
and restart the host with the connection enabled.
