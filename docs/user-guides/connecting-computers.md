# Connecting Computers and Mobile Devices

GOAT lets you link multiple computers (Mac, Windows, Linux) and mobile devices (iPhone, iPad, Android) so you can view status, switch machines, and dispatch work from one place.

## Recommended Way: Pair GOAT to GOAT (No SSH Needed)

When both computers have GOAT 2 installed, you do **not** need to configure SSH, IP addresses, or macOS Remote Login.

1. Install and open **GOAT 2** on the second computer.
2. On your primary computer, open **Settings › Machines** (or **Fleet › Add a machine**).
3. Click **Add a machine** and follow the GOAT pairing / join-code flow.
4. Enter the join code on the second computer, then confirm the 6-digit verification code and device trust prompt on both computers.
5. Wait a few seconds for the connection status to show **Online**.

## How Accounts and Tokens Work Across Linked Computers

- **Running a thread on Machine A from Machine B** uses Machine A's installed providers, accounts, and tokens. Credentials never cross the network to another machine.
- **Running a thread locally on Machine B** uses Machine B's own providers and accounts.
- Signing into the same GOAT account on two computers does not automatically pair them until you complete the **Add a machine** pairing flow.

## Connecting a Phone or Tablet

1. Install the GOAT 2 mobile app on your iPhone, iPad or Android device. The [download page](https://trygoat.ai/download/) has the links.
2. On your computer, open **Settings › Machines › Devices that can connect › Pair a device** to generate a QR pairing code (also available under **Settings › Phone & Devices**).
3. Scan the QR code from the mobile app and confirm the 6-digit verification code to link the device.

### Headless Linux Servers (CLI)

On a headless Linux server without a Desktop GUI, link your phone directly from an interactive SSH terminal:

- **QR pairing (single-command interactive flow):**
  1. Run `goat2 connect invite --phone --wait`.
  2. Scan the printed QR code or URI in the GOAT mobile app.
  3. Confirm that the 6-digit verification code printed in your terminal matches the mobile app, then type the 6-digit code (or `y`) to approve.
- **Two-step QR pairing or "Connect with Google" phone admission:**
  1. After scanning a QR from `goat2 connect invite --phone` or signing in with Google on mobile against this server, run `goat2 connect phone pending` in your own interactive terminal (never with `--json`, in a pipe, or inside an agent shell) to inspect pending requests and their 6-digit verification codes.
  2. Approve from your interactive terminal only after verifying the 6-digit code on both screens: `goat2 connect phone approve <request_id> --verify-code <6-digit>` (or omit `--verify-code` to be prompted).
  3. To reject an unrecognized request, run `goat2 connect phone deny <request_id>`.
  4. List paired devices anytime with `goat2 connect phone list`.

## When to Use SSH Instead

Only use the **SSH** option in **Add a machine** if you are connecting to a remote Linux server or headless host where you want GOAT to reach it over SSH rather than pairing two desktop GOAT apps.
- SSH requires the target machine's network address (reachable on the same LAN or VPN/Tailscale), username, port (default `22`), and Remote Login / `sshd` enabled on that host.
- If two desktop computers are on different networks, use GOAT's built-in Pen 2 pairing instead of local LAN IP addresses (`192.168.x.x`).

## The goat2 Command of the Desktop App

The desktop app brings the `goat2` command with it.

- **Windows:** setup adds it to the PATH of your user account. Open a new terminal to use it. Uninstalling the app takes it away again. It works in Command Prompt, PowerShell and Git Bash. Windows runs it through a `.cmd` file, which cuts text at a line break. In PowerShell, what follows an `&` in the text can even run as a command of its own, so do not pass text from others that way. Git Bash has neither limit.
- **Linux:** the app links `~/.local/bin/goat2` to itself when it starts. If your terminal does not find `goat2`, add `~/.local/bin` to your PATH, or sign in again. The app makes no link when it lies in a folder other accounts can write to, such as `/tmp`.
- **macOS:** the app links the commands into `~/.local/bin` when it starts.

A `goat2` program that GOAT did not make is never replaced. On macOS, a link in `~/.local/bin` that leads nowhere is. With Stable and Nightly installed side by side, `goat2` is the one of Stable. An installed GOAT server keeps its own `goat2` on Linux and macOS.

## Uninstalling GOAT 2 from a Server

Run `goat2 uninstall` on a machine that runs the GOAT 2 server (installed with the server installer or over SSH). Use a terminal outside GOAT, such as SSH: a terminal inside GOAT ends together with the server.

1. See what goes: `goat2 uninstall --dry-run`. Nothing is changed.
2. Uninstall: `goat2 uninstall` shows the same list and asks. In a script, use `goat2 uninstall --yes`. Add `--json` for machine-readable output.

It removes the background service (or, in containers without a service manager, the keepalive loop that restarts the server), the `goat2` commands in `~/.local/bin`, the installed server versions, the Pen 2 service, and the Chrome bridge registration.

- **Your data stays.** Conversations, settings, sign-ins, and the apps installed in GOAT with their data are in the data folder (`~/.goat2` unless you chose another), and a new install uses them again. `goat2 uninstall --purge-data` deletes them too, including the git worktrees GOAT manages and any uncommitted work in them. This cannot be undone. GOAT's own folders (`~/.goat2`, `~/.goat2-release` and `~/.goat2-dev`) go with everything in them, also a file you put there yourself. A folder you chose is refused when it holds a name GOAT does not use. The folder is kept when the Pen 2 service in it could not be stopped.
- **Other installs stay.** Anything that belongs to another data folder or channel (for example Nightly beside Stable), to the desktop app or to another program is skipped and listed with the reason. If another data folder still uses the same installed versions, those versions and the commands stay.
- **The machine stays in its mesh.** To remove it from your other computers, run `goat2-pen leave` before you uninstall, or run `goat2 machines decommission` from another computer, which drains, uninstalls and forgets it in one go.
- **The desktop app** stays. Quit it before you run `goat2 uninstall` for its data folder. On macOS and Windows you remove the app the usual way. On Linux you quit it and delete its folder, and `~/.local/bin/goat2` too if it leads into that folder. `goat2 uninstall`, run from the app's own `goat2`, takes that link away as well, but it also removes a GOAT server of this data folder. The app makes the link again if you start it once more.
- **Windows** cannot delete the program that is running: the last version folder is left, and the command prints its path so you can delete it afterwards.

The command ends with exit code `0` when it is done, `1` when it refused or something could not be removed (the output says what and why), and `2` when it still needs `--yes`.
