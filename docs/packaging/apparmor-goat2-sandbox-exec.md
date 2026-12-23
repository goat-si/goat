# AppArmor profile for goat2-sandbox-exec

**Not needed yet.** No agent uses the Vault fence, and `workflow.run` always takes the launcher beside `goat2-host`, which this
profile does not cover. Only sandboxed project scripts can use the copy below, when the host runs with
`GOAT2_SANDBOX_EXEC_BIN=/usr/lib/goat2/goat2-sandbox-exec`. For anything else the profile only gives up protection.

Ubuntu 23.10 and later stop ordinary programs from creating user namespaces
(`kernel.apparmor_restrict_unprivileged_userns=1`). GOAT's sandbox launcher needs one for two things:

- the Vault fence, which will hide GOAT's credentials from agents with full access. No agent uses it yet
- the ordinary sandbox when it may write to a workspace

Without the profile, a full-access agent will still start, but without the fence. GOAT then reports
`user_namespace_blocked` and does not use saved secrets on its own. A sandboxed run that writes to a workspace is refused.

Only three reasons let a full-access agent start without the fence: `user_namespace_blocked`, `launcher_missing` and
`kernel_too_old`. They describe the machine. After any other refusal, for example `data_folder_changed`, the agent does
not start, because an earlier agent could have caused it. The launcher looks at the paths first, so such a refusal can
appear with and without the profile.

GOAT does not install this profile. An administrator of the machine decides.

## Before you install it

The profile belongs to a path, so whoever can write that file decides what the permission is used for. Use it only
for a copy that belongs to root, in a folder only root can write. The default installation in
`~/.local/share/goat2-host` and an AppImage do not qualify.

What the profile changes:

- `goat2-sandbox-exec` may create user namespaces. The profile restricts nothing else.
- Programs started by the launcher keep the permission. A fenced agent and its tools can create user
  namespaces, which Ubuntu normally prevents. They still cannot mount anything.
- Any user of the machine can start the launcher, and so get a program that may create user
  namespaces. On this machine the Ubuntu restriction then no longer protects against a kernel flaw that needs one.

## Install

Copy the launcher that came with your GOAT version. It is in the same folder as `goat2-host`. That is
`~/.local/share/goat2-host/versions/<version>` for a server installation and `resources/bin` in the Linux desktop
package. Versions from before the launcher was shipped do not have it. Repeat this step after each GOAT update.

```sh
sudo install -D -o root -g root -m 0755 goat2-sandbox-exec /usr/lib/goat2/goat2-sandbox-exec
```

Save this as `/etc/apparmor.d/goat2-sandbox-exec`:

```
abi <abi/4.0>,
include <tunables/global>

profile goat2-sandbox-exec /usr/lib/goat2/goat2-sandbox-exec flags=(unconfined) {
  userns,

  include if exists <local/goat2-sandbox-exec>
}
```

Load it. It is loaded again at every start of the machine.

```sh
sudo apparmor_parser -r /etc/apparmor.d/goat2-sandbox-exec
```

The profile has an effect only when GOAT starts the launcher from exactly this path.

The launcher refuses to start an agent that could change the launcher's own folder. GOAT has to name
`/usr/lib/goat2` as a read-only folder in the fence policy, beside the folder of the running host.

## Check

```sh
sudo aa-status | grep goat2-sandbox-exec
```

No session shows a fence status yet. Once agents use the fence, a new session with full access should no longer report
`user_namespace_blocked`.

## Remove

```sh
sudo apparmor_parser -R /etc/apparmor.d/goat2-sandbox-exec
sudo rm /etc/apparmor.d/goat2-sandbox-exec /usr/lib/goat2/goat2-sandbox-exec
```

Agents that are already running keep the fence they started with.

## Other systems

- Systems without this restriction need no profile.
- In a container, the container's own settings decide whether user namespaces are allowed.

