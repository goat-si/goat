# A live picture that a change overtakes

While the host wrote a live picture, any change of the live view state made it give up on that picture and end the
viewer's whole connection. The chat and everything else on that connection went with it and had to reconnect.

The signal for "the state changed" is one for the whole engine. Stop, pause, a mode change and a window that changes its
size during a person's control trip it, and so does another viewer that opens or closes a live card. The slower a
connection, the longer a picture is being written, so slow phone connections were hit most.

## Rule

- A picture is checked right before its write starts. If the state changed since it was taken, it is dropped unsent.
- A picture whose write has started is finished. The connection stays open.
- The news of the change, such as the `private` wipe, is written after it on the same connection.

A WebSocket frame announces its length first, and the socket layer holds the whole frame from the moment it takes it. So a
started frame can only be finished or lost together with the connection. Nothing cuts it short any more, so the
stream always stays whole.

The same rule holds for `/mesh/panel_stream`, where a person watches a thread of another machine. A peer that loses its
permission still loses that stream at once, also in the middle of a write. A screen relay request that runs out of time
still ends the connection, because it must never arrive late.

## What this gives up

Before, a started picture was never completed after Stop, Pause, Private or Revoke. Now it is. The picture was taken while
it was still allowed, and it always arrives before the news of the change, never after it. A fast connection behaved like
this already, because the picture was through before the change came.

## Proof

`ws_preview_frame_overtaken_mid_write_is_finished_before_the_wipe` drives the real hub and real WebSocket framing over a
pipe of 64 bytes. On `goat2` at `5d1e2a5ad52` the viewer never gets a whole frame and the writer reports the connection
as closed. With the change the viewer gets the whole picture and then the wipe.

NOT RUN: live view over a slow phone connection, and Linux and macOS.