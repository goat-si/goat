# Headless Linux Keep-Awake (`polkit` Setup)

## Why This Is Needed

On Linux, `goat2-host` prevents idle sleep (and optionally display sleep when `keepAwakeDisplay` is enabled) using `systemd-inhibit --mode=block` over `systemd-logind`.

On an interactive desktop session, `polkit` typically allows active seat users to take `inhibit-block-sleep` and `inhibit-block-idle` locks without prompts. On a **headless Linux host** (a `systemd` service, SSH session, or `tmux` session without an active local graphical seat), `systemd-logind` rejects non-interactive inhibit requests with `AccessDenied`, and `goat2-host` degrades cleanly (`capability=keep_awake status=degraded reason=Rejected`).

Installing a least-privilege `polkit` rule grants **only** the two required inhibit actions (`org.freedesktop.login1.inhibit-block-sleep` and `org.freedesktop.login1.inhibit-block-idle`) to the dedicated user/group running `goat2-host` — never wildcard `org.freedesktop.login1.*` permissions.

> **Never auto-installed**: `goat2-host` never modifies `/etc/polkit-1/` automatically. Review and install the template explicitly as a system administrator.

## 1. Check Your `polkit` Version

```bash
pkaction --version
```

- **polkit >= 0.106** (Ubuntu 24.04+, Debian 12+, Fedora, Arch, RHEL/Rocky 8+): use the JavaScript `.rules` template.
- **polkit 0.105** (Ubuntu 20.04/22.04, Debian 11): use the legacy `.pkla` template.

## 2. Install the Template

### Modern Linux (`polkit >= 0.106`)

Template: [`docs/operations/polkit/50-goat2-keep-awake.rules`](./polkit/50-goat2-keep-awake.rules)

```bash
# Replace "goat2" with the dedicated Linux user/group running goat2-host if different.
sudo install -o root -g root -m 0644 \
  docs/operations/polkit/50-goat2-keep-awake.rules \
  /etc/polkit-1/rules.d/50-goat2-keep-awake.rules
```

`polkitd` watches `/etc/polkit-1/rules.d/` and reloads automatically; if needed, restart it with `sudo systemctl restart polkit`.

### Legacy Debian / Ubuntu (`polkit 0.105`)

Template: [`docs/operations/polkit/50-goat2-keep-awake.pkla`](./polkit/50-goat2-keep-awake.pkla)

```bash
# Replace unix-user:goat2 / unix-group:goat2 with your host account if different.
sudo install -o root -g root -m 0644 \
  docs/operations/polkit/50-goat2-keep-awake.pkla \
  /etc/polkit-1/localauthority/50-local.d/50-goat2-keep-awake.pkla
```

Ensure `/etc/polkit-1/localauthority` retains standard root-only directory permissions (`0750 root:polkitd` or `0700 root:root`).

## 3. Verify Non-Interactive Acquisition

Run as the dedicated `goat2-host` user from a non-interactive SSH or `systemd` context:

```bash
# Test idle sleep inhibition (Level::Idle)
sudo -u goat2 systemd-inhibit --what=sleep --mode=block --who=GOAT --why="polkit verification" true

# Test display + sleep inhibition (Level::Display)
sudo -u goat2 systemd-inhibit --what=idle:sleep --mode=block --who=GOAT --why="polkit verification" true
```

Both commands should exit with status `0` and print no authorization error. While an agent turn or active remote session is running, verify the live lock with:

```bash
systemd-inhibit --list
```

## 4. Battery Safety Guard

Even with `polkit` installed, `goat2-host` automatically declines new keep-awake assertions and immediately releases active holds whenever the machine is running on internal battery power with aggregate charge `< 20%`. Reconnecting AC power or charging back to `>= 20%` re-enables keep-awake automatically.
