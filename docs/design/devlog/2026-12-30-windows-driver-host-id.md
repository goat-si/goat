# The Windows driver did not know its host

The embedded driver takes some calls only from the host process that started it. On Windows it trusts a connection when
the client runs as the same user and has the process id in `CUA_DRIVER_EMBEDDED_HOST_PID`. Linux and macOS drivers look
among their own ancestors. The host never set the variable for a directly started driver, so the Windows driver trusted no
one. The host now sets it at the daemon start, to its own process id.

| What the 0.87 driver gives a trusted connection | Sent by the host | Windows before |
| --- | --- | --- |
| a person's input in live view (`owner_input`, `_input_origin`) | yes | refused, and the person lost control |
| `turn_ended`: release held input and focus, park the cursor | no, only tests call it | refused with `unauthorized_peer` |
| `host_cursor_frame`, `host_cursor_forget` | yes, one connection for each frame | refused |
| `trusted_session_begin` and `_resume` | no | refused |
| session mode fields in `authorization_status` | no | left out |

An agent must not pass for a person. Only the planned inputs dropped the two marks before. Now every call drops them where
it leaves the host, nested ones too, and live view uses one separate function that keeps them.

The driver remembers a person's input for the session and then hides the agent cursor. All threads share a session, so the
cursor would have stayed hidden until the driver restarts. Off macOS the host now says `_input_origin: agent` on the other
calls to the embedded driver, which clears that. Window reads carry no mark, so the live pictures and the size check before
a person's click leave the cursor hidden. All tools of the 0.87 drivers but `end_session`, which was left out, gave the same
reply with and without the mark, 66 on Windows and 69 on Linux.

The process id could be given to another process after the host is gone. The driver does not live that long: it ends when
its stdin closes, and Windows ends it with the job when the host's handles close. With the host killed, the driver was gone
after 19 ms.

NOT RUN: the cursor and a person's input on an unlocked Windows desktop. The driver removes a cursor when the connection of
its frame closes, so the host's frames should show at most a short flash there.
