# Driver arguments on Windows and Linux

The 0.87 Windows and Linux drivers refuse a whole call over one argument they do not know. The host planned some calls
for the macOS driver on every OS, so a person's click, right-click, drag, scroll, typing and keys in live view were all
refused there. An agent's drag, scroll and hover by screenshot position were refused as well.

| Argument | Sent for | Windows 0.87 | Linux 0.87 | Now |
| --- | --- | --- | --- | --- |
| `post_action_wait` | all live view input | refused | refused | sent on macOS only |
| `window_basis` | live view pointer input | refused | refused | sent on macOS only, see below |
| `snapshot_id` | agent pointer input by screenshot position | `click`, `right_click` only | refused | checked by the host where the tool lacks it |
| `action` | agent click, right-click | `click` only | refused | refused by name, nothing sent |
| `count` | agent right-click | refused | refused | 1 is left out, more is refused by name |
| `replace` | agent typing | refused | refused | refused by name, points to setValue |
| key `plus` | live view | unknown key | known | `+` on Windows |

Both dropped checks protect against a click in the wrong place, so the host does them. For an agent the window must still
have the position and size it had in the screenshot. For live view the host reads the window right before the input and
compares its size. The driver takes the window's position itself when it sends the input. Control, stop and pause are
checked again after each added read.

`list_windows`, the screenshot and the tree read of the Windows driver report the same bounds for a normal, moved,
maximized and frameless window, one partly off the screen, and Edge. The invisible resize border is in none of them.
Only the picture is 2 pixels smaller, because the driver cuts 1 pixel from each side and adds it back for a point.

A resized window used to lock a person out of live view on Windows and Linux: the host kept the size of the agent's last
screenshot, and the agent cannot take one while the person has control. Now each live picture stores the window size from
its own driver reply. A click counts in the size handed out with control. When the window has another size, the click is
refused and control ends, and taking control again hands out the size of the newest picture.

One gap stays. The host knows which picture it queued for a viewer, but not which one the person sees. When a window
changes its size and the person takes control before the next picture arrives, control can hand out the new size while the
old picture is still shown. A click then lands in the wrong place of the same window. A probe that forced this before every
click sent 2 of 60 clicks on another size with fast picture writes, and 16 of 40 with writes of 700 ms. Handing out the size
of the picture before the last made it 5 of 60 and 3 of 40, and more than doubled the refused clicks, so it was dropped. A
real fix needs the size or number of the picture sent back with each click, which changes the wire.

A person's input also needs the driver to trust the host's connection. On Windows that comes from the change in
[2026-12-30-windows-driver-host-id.md](./2026-12-30-windows-driver-host-id.md), which this one builds on. The size is read
before the input, as an ordinary read, and only the input itself goes out as the person's.

NOT RUN: where a person's click lands on an unlocked Windows desktop. The test machine's screen was locked.
