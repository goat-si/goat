# Connecting Computers and Mobile Devices

GOAT lets you link multiple computers (Mac, Windows, Linux) and mobile devices (iPhone, iPad) so you can view status, switch machines, and dispatch work from one place.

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

## Connecting iPhone or iPad

1. Install the GOAT 2 mobile app on your iPhone or iPad.
2. On your computer, open **Settings › Machines › Devices that can connect › Pair a device** to generate a QR pairing code (also available under **Settings › Phone & Devices**).
3. Scan the QR code from the mobile app and confirm the 6-digit verification code to link the device.

## When to Use SSH Instead

Only use the **SSH** option in **Add a machine** if you are connecting to a remote Linux server or headless host where you want GOAT to reach it over SSH rather than pairing two desktop GOAT apps.
- SSH requires the target machine's network address (reachable on the same LAN or VPN/Tailscale), username, port (default `22`), and Remote Login / `sshd` enabled on that host.
- If two desktop computers are on different networks, use GOAT's built-in Pen 2 pairing instead of local LAN IP addresses (`192.168.x.x`).
