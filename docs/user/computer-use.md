# Computer use

Computer use lets agents see and use apps on the computer that runs your GOAT
environment. By default agents can use every available app and foreground input
without an approval card, including work that runs unattended. **Strict input
guards** is the opt-in block mode. It is powered by
[Cua Driver](https://cua.ai/docs/cua-driver).

Computer use is off until you turn it on, and it works on macOS, Windows, and
Linux.

## Turn it on

The first time you open the desktop app, GOAT asks whether agents may use this
computer, or on a later launch when it has another first-run question to ask
first. Choose **Later** to leave it off; GOAT does not ask again.

You can turn it on or off at any time in **Settings → Integrations → Computer
use**. Pick the environment whose computer agents should use, then turn on
**Computer use**. On mobile, use **Settings → Agent behavior → Computer use**.

An outside MCP client with `settings:write` can turn it on or off with
`computer_use.update`; check the result with `host.status`. Create a scoped
client token with `goat auth client create --scope orchestration:operate
--scope settings:write` or approve
full access in OAuth. Someone at the machine still needs to grant any required
operating system permissions. Agents running inside GOAT cannot change this setting.

Agents get the computer use tools from their next turn, including sessions that
are already open; Pi picks them up the next time it starts. Once an agent has
the tools, approving an app request lets it continue in the same turn. Plan
mode and read-only sessions never get them. Agents running in the cloud and
Muse Code do not get computer use, because it controls the computer that runs GOAT.

## What agents can use

Agents can see the screen and use the apps that were installed when computer use
started. With **Strict input guards** off, this includes password managers,
System Settings, login and security prompts, Screen Time, Terminal and iTerm.
They cannot use the clipboard, install anything, change computer use's settings,
or close apps. To let agents use an app you installed later, turn computer use
off and on again.

GOAT's own windows are always blocked. With **Strict input guards** on, GOAT
also blocks password managers, System Settings, login and security prompts, and Screen Time. Full access
started by a bot, channel, schedule, webhook, or another environment cannot
control Terminal or iTerm. An organization can block more apps by adding their
bundle IDs to `cuaDeniedApps` in the environment's `userdata/settings.json`,
and input without an identifiable target is refused; only a person can change
these settings.

These restrictions do not replace operating-system permissions or driver and
target checks. A missing app, unavailable driver, or refused action still
reports its real error.

## Ask an agent to work across the browser and apps

Agents read and use web pages in GOAT's built-in browser by default, including
pages that build their content with scripts. To have an agent use another
browser tool instead, name that tool in your request.

To keep agents away from a site, select an environment and add its host under
**Settings → Integrations → Browser → Blocked browser hosts**. On mobile, use
**Settings → Agent behavior → Preview browser**. Enter a host such as `example.com`, without a
scheme or path; its subdomains are blocked too. The list starts empty and you can remove hosts at
any time. GOAT stops agents from opening or acting on blocked sites, and if a page sends the browser
there anyway, the agent loses access to that tab for the rest of the turn. A later turn can use it
once the tab is on an allowed host.

Ask an agent to use a page in GOAT's built-in browser and an app on the computer
running that GOAT environment in the same task. Point it to a specific tab or
app when you start the turn. In the web or desktop composer, type `@` and pick
the tab from the list; the agent then works in that exact tab, even if its title
changes. Tabs that open inside the desktop app rather than on the GOAT
environment are not listed, and the mobile app cannot pick a tab yet. A tab you
opened stays yours; GOAT releases the agent's control when the turn ends. Tabs
the agent opened close when the turn ends or you press **Stop**; if one cannot
close, the thread says so and you can close it yourself. The agent may ask you
to approve an app or finish a private step.

Watch the browser and app tiles while it works. Use **Take control** or **Stop**
on the affected tile, or **Stop all** to end every agent's screen work on that
computer. The agent checks the screen again after you hand control back. A
password or passkey step in a browser tab pauses its view and input. In desktop
apps this is switched off for now; see
[Work that runs on its own](#work-that-runs-on-its-own).
When an agent asks for a password for a sign-in page, the card shows the site.
GOAT types the password into that site's password field, and the agent gets only a reference.

An agent can also request a login with a username and password. The agent never sees either value;
GOAT fills them only on the site named in the request, and each login is used once. If a fill
stops partway, the agent needs a new login request.
You can also add an authenticator setup key to the login request. GOAT generates the code without showing the key or code to the agent, and codes remain available for a short time after the login is filled.

An agent can request payment card details for a named site. The agent never sees the values, and
GOAT fills them only on that site. Each card is used once; if a fill stops partway, the agent needs
a new card request.

The cursor mark shows where the agent is working; it does not prove an action
succeeded. If an outcome is uncertain, ask the agent to inspect the target
before it tries another action.

## Let an agent use a tab in your browser

An agent can work in one tab of your own Chrome or Edge, signed in as you, on
only the sites you allow for that thread. When the agent asks, its request card
shows the window title and site; approve the card to let it use the tab. You can
also open **Your browser** in the thread's browser panel, or choose **Let GOAT
Use a Browser Tab…** from the desktop menu, then pick a window and site.
A client without permission to change settings can decline a request but cannot
approve it.

An attached tab shows **Agent attached**. Use **End** to end the attachment or
**Revoke** to remove a site's permission. **Stop**, a move to a site outside the
allowed sites or to a blocked site, and a GOAT driver restart also end the
attachment. Pressing Esc stops desktop control, not a claimed tab; use **End**
or **Stop** for that tab. Blocked browser hosts apply to claimed tabs too.

The picker cannot list a browser that already has a claimed tab; end that claim
first. It also cannot list a browser that computer use does not allow. This
option requires a Computer Use driver that supports browser claims; otherwise
it is unavailable.

## Site notes

GOAT can remember short notes about a site's procedures and quirks for future browser work.
Open **Settings → Memory → Sites** on the environment to view, edit, delete, or restore its
default notes. Notes belong to an HTTP or HTTPS origin and are limited to 1024 UTF-8 bytes.
Agents can save notes for sites they have visited; GOAT presents a site's note once per thread.
Do not put passwords or other secrets in notes. GOAT rejects some recognizable credentials and
password or token assignments, but that check cannot identify every secret.

## Sites you are signed in to

A tab an agent opens starts with no saved sign-ins, so it cannot reach your accounts unless
you choose a profile for it. To let an agent work in a site as you, add a profile under
**Settings → Integrations → Browser profiles**, open a tab with that profile and sign in
there, then ask the agent to use the profile by name. GOAT never moves an agent to another
profile on its own; when more than one profile could be meant, the agent has to ask you which.
A profile you filled by [importing another browser's sessions](browser-import.md) counts as one
you chose for agents too, so import only the sessions you want an agent to be able to use.

A profile keeps its sign-ins where an agent first used it: in the desktop app, or in the
browser of the GOAT environment. Agents can use it only there, and GOAT tells the agent why when
that place is not available.
The environment keeps the profile list it last received from your GOAT apps, so agents and
scheduled tasks can open a profile by name after the server restarts, before an app reconnects.

When an agent fills a password, it hears that the sign-in finished only after you hand the
tab back. Screenshots and recordings of that site stay off for the rest of the thread, and for
other threads that use the same profile. GOAT hides the password in what agents read when the
page shows it as typed or in the usual web encodings; a site that changes it some other way can
still show it, so give passwords only for sites you trust.

## App and foreground approvals

With **Strict input guards** off, every thread uses every app and foreground
input without asking, whatever started its turn: you, GOAT Bot, a scheduled or
webhook task, Slack, another channel, or another environment. It does not need
full-access mode or an entry in **Allowed apps**. Its control remains
time-limited and Stop, pause and expiry still end or suspend it.

With **Strict input guards** on, a thread in full-access mode keeps this
automatic admission. In other modes, the agent asks before it uses an app. The
request names the apps and says when approval expires. Approve it in a GOAT app
and the agent continues in the same turn, using those apps until then. Until
approved, it can list apps and windows but cannot look inside or type into them.
Choose **Allow for this conversation** to let the thread request those apps again without another
card until you stop its computer use. That choice survives a server restart, and ends when you
use **Stop**, **End computer use**, **Stop all**, or turn computer use off. Choose **Always allow**
to let threads request the apps on this environment without another card; remove an app under
**Settings → Integrations → Computer use → Allowed apps**. Removing it also ends admissions
that depend on that standing choice. Each request still receives a
time-limited admission shown in the thread, which you can end early.
After you have approved computer use on this environment once, naming an app in your own message can also allow it for the conversation without another card.
A request for foreground control says so; approving it lets the agent bring
apps forward and use keyboard or pointer focus for the stated purpose. Agents
cannot screenshot the whole display; they look at one window at a time. On
Windows, a window's screenshot can still include other windows that cover it.

Declining or cancelling ends that request. A newer request replaces the old
one. An agent waits up to ten minutes for your answer, or until the request
expires if sooner. If it stops waiting, answering later wakes the thread so it
can continue.

On a Mac, a few actions, such as saving a document while its app stays in the
background or renaming a file through Finder, also need macOS Automation
permission for that app. macOS asks once per app. Until someone at the Mac
answers, or while it is off in **System Settings > Privacy & Security >
Automation**, the agent stops that action and tells you, naming the app when it
can.

By default GOAT adds no approval or input checks of its own: agents click by
element, key or point, bring a window forward when a background click does not
land, and keep going after a step whose effect they could not confirm. What
macOS, Windows, Linux or the driver refuses still comes back to the agent.

To have GOAT check input before it is sent, turn on **Strict input guards** under
**Settings > Integrations > Computer use > Advanced**. With it on, a call that
would move your pointer does not run unless **Let agents move my pointer** is
also on, sending in a chat app needs the agent to say it is sending, paste,
renaming a list item by typing and clicks outside the window are refused,
foreground is used only after element and keyboard tries, approved-app lists,
`cuaDeniedApps` and the remote-origin Terminal block apply, and a failed step
stops the steps after it.

On a Mac, turn on **Keep my current Space** under **Settings > Integrations >
Computer use > Advanced** to work with background windows while you stay on your
desktop. Before an agent brings a window forward, GOAT checks its Space. A
window on another Space needs a one-time approval in the requesting thread.
Decline to skip it. Approval covers bringing that exact window forward once.
The card closes if the request is cancelled, the driver pauses, or the Screen Code
cell runs out of time. Time spent waiting for you to decide does not count against
the driver’s execution timeout.
If GOAT cannot identify the window or its Space, the action stops. Use a single
window action for foreground work. App launches, foreground batches and foreground
browser actions without a verifiable native window are blocked. This also
applies to Full Access and works with Strict input guards off. The check happens
before dispatch. Applications and Mission Control can still change Spaces on their own.

**Stop** on a thread stops its computer use at once, even in the middle of an
action sequence. Pause, takeover and private mode also revoke foreground
control. After pause or Stop, an automatically admitted thread gets foreground control
automatically only on its next turn. On a Mac with Input Monitoring allowed for
GOAT Computer Use, press **Esc** to stop all active computer-use sessions on that Mac.

Full access skips app and foreground approvals even with **Strict input
guards** on. Strict mode's protected-app and input rules still apply. A secret
field in a browser tab always pauses agents, each action stays within what its
call may reach, and unattended work still shares the screen one thread at a
time. **Stop**, **Stop all** and turning computer use off end it.

Once admitted, agents keep working while you use the keyboard and mouse. Use
**Stop**, **Stop all**, or **Hand back** when you want to interrupt them; a
password, one-time code, or passkey field in a browser tab still pauses them
automatically.

## Watching agents

Open thread details on web and choose **Show input history**, or open the thread
actions menu in the mobile header and choose **Computer use history**. History
shows the apps or browser hosts the agent used, its actions and their outcomes.
You can also open it from a computer-use or browser action in the thread.
History is kept for 30 days. Typing is recorded as a length unless you enable
**Keep typed text** in computer-use settings and GOAT confirms it reached a
normal browser field. Desktop typing is never kept as text.

While agents use the built-in browser or this computer, GOAT shows them in a
stack at the right of the window, one tile each, with what the agent works on,
its thread and whether the agent or you are in control. Browser tiles show a
small live picture; it pauses while the stack is hidden or GOAT is in the
background. Click a browser tile to open its full preview, where **Take
control** hands it to you.

**Stop** on a tile stops that agent until you choose **Hand back**. On a tile
for this computer, Stop also ends that thread's approval, so its apps are free
for other threads at once. On its next turn, the thread asks again unless it is
in full access. **Stop all**
at the top of the stack stops every agent on this computer, including approved
work that runs on its own. While a page asks for a password, a one-time code or
a passkey, its tile reads **Private (paused)** and agents can neither see nor
use the page until you leave that field. If the screen locks, computer use pauses
and the computer-use card reads **Screen locked**. Unlock the screen and choose **Hand back**
to continue.

The GOAT menu bar or taskbar menu offers the same stops, per app or all at
once; its **Stop All Computer Use** also stops agents in browser tabs, like
Stop all here.

When an agent needs you for a step it cannot do, such as a sign-in, a second
factor or a CAPTCHA, it asks: its tile reads **Waiting for you** with what it
needs, and the request also appears in its thread on every device. The agent
stays off that tab, or off this computer, until you finish the step and choose
**Hand back**, or answer the request in the thread. Then the agent picks up
where it stopped. If nobody answers within 30 minutes, the request expires and
the agent hears that too.

## The Computer Use skill

Every turn that gets the computer use tools also gets GOAT's built-in
**Computer Use** skill. It tells agents to work in one window at a time, run
steps they have already decided as one batch and check the result, make sends,
purchases and deletions one checked step at a time, stop when you take over or
press Stop, and hand sign-ins, payments, and other private steps to you. It
appears as a built-in skill in the composer's `$` menu.

To keep the tools without the skill, turn off **Computer Use skill** under
**Computer use** in the same settings.

## Work that runs on its own

GOAT Bot, work started from Slack or iMessage, scheduled and webhook tasks, and
threads any of them start use every app and foreground input without asking
while **Strict input guards** are off. With them on, only full-access work keeps
that automatic admission; other work needs approval. When such a thread needs approval, GOAT asks in that
thread. The request names the thread, this computer, what the agent wants to do,
and until when. Someone allowed to change this environment's settings approves
it in a GOAT app; a reply in a chat channel does not count.

In full access mode, a thread started from another computer's GOAT uses every
app here beside the threads you run, rather than waiting for the screen.
Detecting secret fields in desktop apps is switched off while it is being
fixed, so a secret field in a desktop app does not pause agents.
Admitted work keeps running while you use the keyboard and mouse. Approval lasts
until the time shown and does not approve each action. If the agent already has
the tools, it continues in the same turn; otherwise, GOAT wakes it in a new turn
with computer use available. Threads approved for different apps work at the
same time, each in its own apps. An app belongs to one thread at a time, and
approving the whole screen waits until no other thread holds an app. While another thread holds apps, an
agent works on its windows in the background and does not bring them to the
front or move the pointer. Threads you run yourself can still use the screen
meanwhile, so they may get in each other's way.
Choose **End computer use** on the request in the thread to stop it early;
turning computer use off also stops it. When the time runs out or you end it,
GOAT stops the agent's computer use right away, even in the middle of an action
sequence: the step already under way finishes, and nothing after it runs.

If such work sends a message to a thread you are running, it does not join your
turn; it waits and runs as that thread's next turn. With **Strict input guards**
on, it gets computer use only when that thread is approved or runs in full access mode.

## macOS permissions

On a Mac, GOAT needs **Accessibility** and **Screen Recording**. When you turn
computer use on from the desktop app on that Mac, GOAT walks you through both
and then checks that they work: it restarts computer use, has it read and
capture one of GOAT's own windows, and shows which check failed if one did. Keep
a GOAT window visible and the Mac unlocked while it checks. **Input Monitoring**
is optional: allow GOAT Computer Use in **System Settings → Privacy & Security →
Input Monitoring** to stop active computer-use sessions by pressing Esc. Without it, use **Stop**
in GOAT.
After GOAT, its helper or the Mac restarts, updates or wakes, the check may need
to run again. In the GOAT desktop app on that Mac, choose **Run check** when it is
available.

If a permission stays off after you allow it, quit and reopen GOAT. After GOAT
updates, **Accessibility** can show as on in System Settings while macOS still
refuses it; switch **GOAT Computer Use** off and on again in **Privacy & Security
→ Accessibility**. If you later
turn a permission off in **System Settings → Privacy & Security**, the setting
shows it as off; choose **Set up** to allow it again.

System Settings can list more than one **GOAT Computer Use**. GOAT and GOAT
(Nightly) each have their own, and only the one for the app you are using
counts. If setup keeps waiting although a row is on, open **Still not allowed?**
under the permission steps: it shows the path and bundle ID of the copy GOAT is
checking, and the Terminal commands that reset that copy only. Removing a row
that belongs to the other app takes away that app's permission.

If setup says **GOAT Computer Use did not answer**, the permissions could not be
read: the helper did not answer when started, stopped, took too long or refused
GOAT. GOAT then does not know whether a permission is missing, so choose **Try
again** before allowing anything again in System Settings. Unless the helper
refused GOAT, setup also keeps asking and goes on by itself once it answers.

When you report a setup that does not finish, send the lines that contain
`Computer use grant read changed` or `desktop.cua.grantRead` from
`desktop.trace.ndjson` in the logs folder (`~/.goat/desktop/userdata/logs` for
GOAT, `~/.goat/desktop-nightly/userdata/logs` for GOAT (Nightly)). Each line
names the copy that was asked, which check asked, and either what it answered
for each permission or why it gave no answer. They hold no screenshots, window
titles or anything you typed.

If agent connections to computer use keep failing on a computer even though its
checks pass, the setting shows why, and agents are told computer use is
unavailable there instead of retrying. It clears as soon as an agent connection
works again.

From another computer or the mobile app connected directly to that Mac, with
permission to change its settings, the switch turns computer use on and you can
approve its requests there, but someone at that Mac still has to grant both
permissions once.

A GOAT server started from a terminal, a service, or another GOAT over SSH
(listed as **Headless server**) cannot use computer use on a Mac, because macOS
would give the permissions to whatever started it. Agents there are told which
GOAT desktop apps the Mac has and whether they are older than that server. At
the Mac or over Screen Sharing, update the desktop app if needed and open it,
then connect to the app's environment and start new threads there. Other GOATs
that reach this Mac over SSH move to the app's server only once the background
server has no running work, and a GOAT app connected straight to the
background server stays on it. Threads already on the background server keep
running there without computer use.

## Windows and Linux

Windows needs someone signed in to the desktop, and Linux needs a desktop
session or a virtual display. On Windows, someone at
that computer may need to respond to a security prompt the first time. GOAT
started over SSH or as a service runs where Windows has no desktop, so computer
use cannot turn on there; start GOAT from the signed-in desktop instead.

On Linux, what agents can do depends on the session:

- **X11, or Wayland with XWayland:** agents read app controls, take window
  screenshots and act in windows. Window screenshots need a desktop that
  composites its windows. GNOME and KDE do; with a bare window manager, start a
  compositor such as picom or xcompmgr.
- **Wayland without XWayland:** agents read app controls but get no window
  screenshots, except on Hyprland, and act only on the window in front. Your
  desktop may ask you to approve screen capture.
- **No screen**, such as a server nobody is signed in to: start a virtual
  display, and GOAT finds it the next time it checks.

  ```sh
  [ -e /tmp/.X11-unix/X99 ] || setsid xvfb-run -n 99 -f "$HOME/.goat-display.xauth" -s "-screen 0 1920x1080x24" xcompmgr >/dev/null 2>&1 &
  ```

  This needs Xvfb with `xvfb-run`, `xauth` and `xcompmgr` (on Debian and
  Ubuntu, `sudo apt install xvfb xauth xcompmgr`). GOAT looks for it only when
  its own environment names no display or Wayland session, as when it was
  started over SSH. Agents open apps there themselves; to start one yourself,
  put `DISPLAY=:99 XAUTHORITY=$HOME/.goat-display.xauth` in front of its
  command. The command does nothing while display 99 is running; if another
  program holds that number, use another number in all three places.

App controls need AT-SPI (the `at-spi2-core` package), the `gdbus` command
(`libglib2.0-bin` on Debian and Ubuntu), and one D-Bus session bus that GOAT
and the apps share; without them agents can still take
screenshots and use the mouse and keyboard. GOAT turns accessibility on when
computer use starts, but Chrome and Electron apps such as VS Code read that
setting only when they open, so quit and reopen apps that were already open.
**Settings → Integrations → Computer → Advanced** shows what is missing on that
computer, with the install command for its distribution.

A screenshot shows the window as the desktop draws it; a part an app never
painted can still show what was behind the window when it opened.

## Other computers

Each connected computer has its own switch. Before you turn it on, Settings
checks that computer's screen: the switch and **Settings → Connections →
Advanced settings → Hosts** show whether computer use is available, limited, or
unavailable there, and why. A computer
with no usable screen, such as a Linux server without a display or Windows
reached over SSH, keeps the switch off. A limited one can turn on and shows
what agents cannot do.

Turning it on downloads Cua Driver to that computer's GOAT folder, under
`tools/cua-driver/<version>`, and checks the download; if that fails, the
switch stays off and says why. GOAT checks the screen again each time computer
use starts. A Mac shows as limited until computer use has run there once and
confirmed both permissions.

## Privacy

Computer use sends no usage data and does not check for its own updates. It
updates with GOAT.

## Turn it off

Turn off **Computer use** in Settings. GOAT stops it right away, and new agent
sessions no longer get the tools. The downloaded driver stays on that computer.
To remove it, delete `tools/cua-driver` in that computer's GOAT folder (for
example `rm -rf ~/.goat/tools/cua-driver`); GOAT downloads it again if you turn
computer use back on.
