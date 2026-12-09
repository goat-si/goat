#!/usr/bin/env python3
"""Paper export (get_jsx, includeNodeIds:false) -> React parts.

  scripts/paper-parts.py <exports-dir>                                            write per-board files and the parts.tsx barrel
  scripts/paper-parts.py --tree <board.jsx> [maxDepth]                             print the element tree with paths
  scripts/paper-parts.py --freeze apps/web/src/paper/parts.tsx                     (re)write the frozen thread parts file from the joined text
  scripts/paper-parts.py --overlay-from apps/web/src/paper/parts.tsx <exports-dir> record value edits (theme tokens) in paper-parts.d/overlay.json
  scripts/paper-parts.py --check apps/web/src/paper/parts.tsx <exports-dir>        fail unless generation reproduces the joined parts text
  scripts/paper-parts.py --check-overlay apps/web/src/paper/parts.tsx              verify overlay entries and frozen thread parts in the joined text
  scripts/paper-parts.py --check-split apps/web/src/paper/parts.tsx                fail unless split/join of the parts text is byte-identical
  scripts/paper-parts.py --print-join apps/web/src/paper/parts.tsx                 print the joined parts text
  scripts/paper-parts.py --write-split apps/web/src/paper/parts.tsx                rewrite the board files from the joined or monolithic text

Generation builds one parts text, the same text --check compares. Plain generation writes that text
split by board into apps/web/src/paper/parts/<board>.tsx (each file has an import header the joiner
strips) and rewrites apps/web/src/paper/parts.tsx as a barrel: export type El once, then export * from
each board. Joining strips those headers and the barrel's re-export block and returns the one text
byte for byte. --check, --check-overlay, --overlay-from and --freeze all read the joined text.

Thread-mode boards (FROZEN_BOARDS) are frozen: their parts come from scripts/paper-parts.d/frozen-thread.tsx, not
from the boards (which were redrawn from GOAT v1 code and are a visual check only).

Paper exports one element per line, indented by depth. The script parses that into a tree and picks
parts by child-index path (e.g. "0.1.2"), each checked by an anchor string that must occur inside the
part, so a board change fails loudly instead of slicing the wrong lines. Parts can replace text lines,
replace whole subtrees with an expression (slots), drop subtrees and add attributes to elements.
Change Paper first, re-export, then fix PARTS below when a board's structure changes.
"""
import json, os, re, sys

class Node:
    def __init__(self, start, indent, line):
        self.start = start; self.end = start; self.indent = indent; self.line = line
        self.children = []; self.text = None
    def tag(self):
        m = re.match(r"\s*<(\w+)", self.line)
        return m.group(1) if m else "#text"

def parse(path):
    lines = open(path).read().split("\n")
    root = Node(0, -1, ""); stack = [root]
    for i, raw in enumerate(lines):
        s = raw.strip()
        if not s or s in ("(", ")"):
            continue
        ind = len(raw) - len(raw.lstrip())
        if s.startswith("</"):
            while len(stack) > 1 and stack[-1].indent > ind:
                stack.pop()
            if len(stack) > 1 and stack[-1].indent == ind:
                stack[-1].end = i; stack.pop()
            continue
        while len(stack) > 1 and stack[-1].indent >= ind and stack[-1].end != -2:
            if stack[-1].indent >= ind:
                stack.pop()
            else:
                break
        n = Node(i, ind, raw)
        stack[-1].children.append(n)
        if s.startswith("<") and not s.endswith("/>") and not re.match(r"^<(\w+)[^>]*>.*</\1>$", s):
            n.end = -2  # open until its closing line
            stack.append(n)
        elif not s.startswith("<"):
            n.text = s
    return lines, root

def find(root, path):
    n = root
    for k in [int(x) for x in path.split(".")] if path else []:
        n = n.children[k]
    return n

def outline(path, maxd=6):
    lines, root = parse(path)
    def walk(n, p, d):
        if d > maxd: return
        for i, c in enumerate(n.children):
            q = f"{p}.{i}" if p else str(i)
            label = c.text if c.text else re.sub(r"style=\{\{.*?\}\}", "", c.line.strip())[:60]
            texts = " | ".join(t for t in subtree_texts(c)[:3])
            print(f"{'  '*d}{q} L{c.start+1}-{c.end+1} {label}  «{texts[:70]}»")
            walk(c, q, d + 1)
    walk(root, "", 0)

def subtree_texts(n):
    out = [n.text] if n.text else []
    for c in n.children: out += subtree_texts(c)
    return out

def block(lines, n):
    return lines[n.start:n.end + 1]

def find_rel(node, rel, name):
    try:
        return find(node, rel)
    except IndexError:
        sys.exit(f"paper-parts: relative path {rel!r} missing in part {name}")

def render(lines, node, *, texts=None, slots=None, drop=(), attrs=None, before=None, after=None, extra_props=None, unstyle=None):
    """Return the part's JSX with substitutions. Paths are relative to node ("" = node itself).
    unstyle: {path: [style text]} removes board style entries the app cannot keep (each must be present)."""
    texts = texts or {}; slots = slots or {}; attrs = attrs or {}; before = before or {}; after = after or {}; unstyle = unstyle or {}
    content = {i: lines[i] for i in range(node.start, node.end + 1)}
    for rel, entries in unstyle.items():
        n = find(node, rel)
        for e in entries:
            if e not in content[n.start]: raise IndexError(f"unstyle {e!r} not on {rel!r}")
            content[n.start] = content[n.start].replace(e, "", 1)
    for rel, a in attrs.items():
        n = find(node, rel)
        content[n.start] = re.sub(r"<(\w+)(\s|>|/)", lambda m: f"<{m.group(1)} {a}{m.group(2)}", content[n.start], count=1)
    ranges = {}
    for rel, expr in slots.items():
        n = find(node, rel); ranges[n.start] = (n.end, [" " * n.indent + expr])
    for rel in drop:
        n = find(node, rel); ranges[n.start] = (n.end, [])
    pre = {find(node, rel).start: expr for rel, expr in before.items()}
    post = {find(node, rel).end: expr for rel, expr in after.items()}
    out = []; i = node.start
    while i <= node.end:
        if i in pre: out.append(" " * (len(lines[i]) - len(lines[i].lstrip())) + pre[i])
        if i in ranges:
            end, repl = ranges[i]; out += repl
            if end in post: out.append(" " * (len(lines[i]) - len(lines[i].lstrip())) + post[end])
            i = end + 1; continue
        ln = content[i]
        st = ln.strip()
        if st in texts:
            ln = ln[:len(ln) - len(ln.lstrip())] + texts[st]
        out.append(ln)
        if i in post: out.append(" " * (len(lines[i]) - len(lines[i].lstrip())) + post[i])
        i += 1
    return "\n".join(out)


# ---------------------------------------------------------------- parts
# (name, board, path, anchor, props, options)
PARTS = []
def part(name, board, path, anchor, props="", **opts):
    PARTS.append((name, board, path, anchor, props, opts))

def check_placeholders(jsx):
    """Empty, small, square boxes filled with a neutral (gray/black) color: Paper's stand-ins for icons
    (TlsIcon, ThreadModelChip, ThreadSidebarTop were all this). Colored dots, traffic lights and white knobs pass."""
    bad = []
    for ln in jsx.split("\n"):
        st = ln.strip()
        m = re.match(r"<(div|span)\b[^>]*style=\{\{(.*?)\}\}\s*/>$", st)
        if not m: continue
        style = m.group(2)
        w = re.search(r"(?<![A-Za-z])width: '(\d+(?:\.\d+)?)px'", style); h = re.search(r"(?<![A-Za-z])height: '(\d+(?:\.\d+)?)px'", style)
        bg = re.search(r"backgroundColor: '#([0-9A-Fa-f]{6})([0-9A-Fa-f]{2})?'", style)
        if not (w and h and bg) or w.group(1) != h.group(1) or float(w.group(1)) > 24: continue
        if bg.group(2) and int(bg.group(2), 16) < 0x80: continue  # a faint tint, not a filled shape
        r, g, b = (int(bg.group(1)[i:i + 2], 16) for i in (0, 2, 4))
        if max(r, g, b) - min(r, g, b) <= 8 and max(r, g, b) < 0xE0:
            bad.append(st[:140])
    return bad

# Thread-mode boards (1NEM-1, 1N65-1, 1OXX-1) were redrawn from GOAT v1 code (goat2 3dfc7d5, 4efcf6e): they are now a
# visual check for the thread view, which renders from lifted v1 components (docs/DECISIONS.md 2026-11-29). Their
# parts are frozen as last generated until each slice retires them: the generator copies them from the current
# parts.tsx instead of reading the board.
FROZEN_BOARDS = {"1NEM-1", "1N65-1", "1OXX-1"}
FROZEN_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "paper-parts.d", "frozen-thread.tsx")

PAPER_DIR = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "apps", "web", "src", "paper"))
DEFAULT_BARREL = os.path.join(PAPER_DIR, "parts.tsx")
BARREL_MARK = "// @paper-parts-barrel\n"
BODY_MARK = "// @paper-parts-body\n"
BOARD_MARK = re.compile(r"^/\*\* (\S+) \S+ \*/\n(?=export function )", re.M)
SEGMENT_MARK = re.compile(r"^// @paper-parts-segment (\d+)\n", re.M)
MAX_PART_LINES = 1000
BOARD_FILE_NAME = re.compile(r"^[0-9A-Za-z][0-9A-Za-z.-]*$")

def frozen_config(anchor, props, opts):
    return json.dumps([anchor, props, opts], sort_keys=True, ensure_ascii=False)

def frozen_block(name, board, path, config):
    src = open(FROZEN_FILE).read()
    m = re.search(r"// frozen-config " + re.escape(name) + r": (.*)\n(/\*\* " + re.escape(board) + " " + re.escape(path)
                  + r" \*/\nexport function " + re.escape(name) + r"\b.*?\n}\n)", src, re.S)
    if not m: sys.exit(f"paper-parts: frozen part {name} ({board} {path}) is not in {FROZEN_FILE}")
    if m.group(1) != config:
        sys.exit(f"paper-parts: the PARTS config of frozen part {name} changed; frozen parts are not regenerated from their "
                 "board (retire the part, or edit the frozen file and its config line together)")
    return m.group(2)

def freeze(parts_tsx):
    """Writes FROZEN_FILE from a generated parts.tsx: every part of a frozen board with its PARTS config."""
    src = read_joined(parts_tsx)
    out = ["// Frozen thread-mode parts (lane F, 2026-11-29). The thread boards (1NEM-1, 1N65-1, 1OXX-1) were redrawn from GOAT v1",
           "// code and are a visual check only; scripts/paper-parts.py copies these into the joined paper parts text as they",
           "// were last generated, until each thread-view slice retires them. Each block follows its PARTS config line; the",
           "// generator refuses to run if a frozen part's config in paper-parts.py no longer matches.", ""]
    for name, board, path, anchor, props, opts in PARTS:
        if board not in FROZEN_BOARDS: continue
        m = re.search(r"/\*\* " + re.escape(board) + " " + re.escape(path) + r" \*/\nexport function " + re.escape(name) + r"\b.*?\n}\n", src, re.S)
        if not m: sys.exit(f"paper-parts: {name} is not in {parts_tsx}")
        out.append(f"// frozen-config {name}: {frozen_config(anchor, props, opts)}")
        out.append(m.group(0))
    open(FROZEN_FILE, "w").write("\n".join(out))

def generate(d):
    boards = {}
    out = ["// GENERATED by scripts/paper-parts.py from exported Paper JSX boards (thread-board parts are frozen copies from",
           "// scripts/paper-parts.d/frozen-thread.tsx).",
           "// Do not edit by hand; pass an external Paper export directory to scripts/paper-parts.py to regenerate.",
           "/* eslint-disable */",
           'import type { AriaAttributes, DOMAttributes, ReactNode } from "react";', "",
           "/** Props spread onto a board element: handlers, aria, data-*, title. */",
           "export type El = DOMAttributes<Element> & AriaAttributes & { title?: string; role?: string; tabIndex?: number; className?: string; [key: `data-${string}`]: string | number | boolean | undefined };", ""]
    for name, board, path, anchor, props, opts in PARTS:
        if board in FROZEN_BOARDS:
            out.append(frozen_block(name, board, path, frozen_config(anchor, props, opts)))
            continue
        if board not in boards: boards[board] = parse(os.path.join(d, board + ".jsx"))
        lines, root = boards[board]
        try:
            node = find(root, path)
        except IndexError:
            sys.exit(f"paper-parts: path {path} not in {board} ({name}); the board changed, fix PARTS")
        body = "\n".join(block(lines, node))
        if anchor not in body:
            sys.exit(f"paper-parts: anchor {anchor!r} not found in {board} {path} ({name}); the board changed, fix PARTS in scripts/paper-parts.py")
        extra = opts.pop("extra_props", None)
        try:
            jsx = render(lines, node, **opts)
        except IndexError:
            sys.exit(f"paper-parts: a slot/attr/before path of {name} ({board} {path}) is not in the board; the board changed, fix PARTS")
        bad = check_placeholders(jsx)
        if bad:
            sys.exit(f"paper-parts: {name} ({board} {path}) draws a Paper stand-in shape where an icon goes; make it a slot and pass the v1 icon:\n  " + "\n  ".join(bad))
        if extra: props = (props + "; " if props else "") + extra
        ind = node.indent
        jsx = "\n".join(l[ind:] if l[:ind].strip() == "" else l for l in jsx.split("\n"))
        jsx = "\n".join("    " + l for l in jsx.split("\n"))
        plist = [p.strip() for p in props.split(";") if p.strip()]
        plist = [p.replace(": object", ": El") for p in plist]
        sig = f"{{ {', '.join(p.split(':')[0].strip() for p in plist)} }}: {{ {'; '.join(plist)} }}" if plist else ""
        out.append(f"/** {board} {path} */")
        out.append(f"export function {name}({sig}) {{\n  return (\n{jsx}\n  );\n}}\n")
    return "\n".join(out)


# ---------------------------------------------------------------- part list
# Paths come from `--tree`; anchors guard them.
P = lambda *a, **k: part(*a, **k)
B = "2R-1"
TB = "0.0.0"          # top bar
RAIL = "0.0.1.0"
SIDE = "0.0.1.1.0"
CHAT = "0.0.1.1.1.0.0"
PANEL = "0.0.1.1.1.0.1"

# Frame: everything outside the five regions comes from the board.
P("Frame", B, "0", "flexBasis", "top: ReactNode; rail: ReactNode; sidebar: ReactNode; main: ReactNode",
  slots={"0.0": "{top}", "0.1.0": "{rail}", "0.1.1.0": "{sidebar}", "0.1.1.1": "{main}"},
  attrs={"": 'data-frame=""', "0.1.1": 'data-card=""'})
P("TopBar", B, TB, "40px", "children: ReactNode", slots={"0": "{children}"}, drop=["1"], attrs={"": 'data-topbar=""'})
P("Main", B, "0.0.1.1.1", "Routine On PR", "chat: ReactNode; panel: ReactNode", slots={"0.0": "{chat}", "0.1": "{panel}"})
P("TopLeft", B, TB + ".0", "300px", "lights: ReactNode; nav: ReactNode; bell: ReactNode",
  slots={"0": "{lights}", "1": "{nav}", "3": "{bell}"}, attrs={"": 'data-topleft=""'})
P("TrafficLights", B, TB + ".0.0", "#FF5F57")
P("NavButtons", B, TB + ".0.1", "M9 21L9 3", "toggle: object; back: object; forward: object",
  attrs={"0": "{...toggle}", "1": "{...back}", "2": "{...forward}"})
P("Bell", B, TB + ".0.3", "M7.5 19C8", "button: object; count: ReactNode", slots={"1.0": "{count}"}, attrs={"0": "{...button}"})
P("TopTitle", B, TB + ".1.0", "Reviewer", "face: ReactNode; name: ReactNode; button: object",
  slots={"0.0": "{face}"}, texts={"Reviewer": "{name}"}, attrs={"": "{...button}"})
P("TopActions", B, TB + ".1.1", "M12 3v18", "split: object; share: object; panel: object; stamp: ReactNode",
  attrs={"0": "{...split}", "1": "{...share}", "2": "{...panel}"}, before={"0": "{stamp}"})
P("TopRight", B, TB + ".1", "space-between", "children: ReactNode", slots={"0": "{children}"}, drop=["1"])

# Rail
P("Rail", B, RAIL, "width: '44px'", "main: ReactNode; extra: ReactNode; home: ReactNode; more: ReactNode; nav: ReactNode; bottom: ReactNode",
  slots={"0": "{main}{extra}", "1": "{home}", "2": "{more}", "4": "{nav}", "12": "{bottom}"},
  drop=["5", "6", "7", "8", "9", "10", "13"])
P("RailMainBot", B, RAIL + ".0", "#0D0D0D", "face: ReactNode; badge: ReactNode; button: object",
  slots={"0.0": "{face}", "1": "{badge}"}, attrs={"": "{...button}"})
P("RailBadge", B, RAIL + ".0.1", "8.5px", "count: ReactNode", texts={"2": "{count}"})
P("RailHome", B, RAIL + ".1", "M15 21v-8", "button: object", attrs={"": "{...button}"})
P("RailMore", B, RAIL + ".2", 'cx="19"', "button: object", attrs={"": "{...button}"})
P("RailActivity", B, RAIL + ".4", "M22 12h-2.48", "button: object", attrs={"": "{...button}"})
P("RailInbox", B, RAIL + ".5", "22 12 16 12", "button: object", drop=["1"], attrs={"": "{...button}"})
P("RailUsage", B, RAIL + ".6", "M5 21v-6", "button: object", attrs={"": "{...button}"})
P("RailPulls", B, RAIL + ".7", "M13 6h3", "button: object", attrs={"": "{...button}"})
P("RailMemory", B, RAIL + ".8", "M12 18V5", "button: object", attrs={"": "{...button}"})
P("RailRoutines", B, RAIL + ".9", "M16 14v2.2", "button: object", attrs={"": "{...button}"})
P("RailMachines", B, RAIL + ".10", 'y="14" rx="2"', "button: object", attrs={"": "{...button}"})
P("RailSearch", B, RAIL + ".12", "m21 21-4.34", "button: object", attrs={"": "{...button}"})
P("RailSettings", B, RAIL + ".13", "M9.671 4.136", "button: object", attrs={"": "{...button}"})

# Bot sidebar
P("Sidebar", B, SIDE, "width: '256px'", "children: ReactNode", slots={"0": "{children}"}, drop=["1", "2", "3", "4", "5", "6", "7"], attrs={"": 'data-sidebar=""'})
P("SidebarSearch", B, SIDE + ".0", "Search", "search: object; compose: object", attrs={"0": "{...search}", "1": "{...compose}"})
P("PinnedGrid", B, SIDE + ".1", "flexShrink: '0', gap: '4px'", "children: ReactNode; root: object", slots={"0": "{children}"}, drop=["1", "2"], attrs={"": "{...root}"})
P("PinnedTile", B, SIDE + ".1.0", "GOAT", "face: ReactNode; dot: ReactNode; name: ReactNode; root: object",
  slots={"0.0.0": "{face}", "0.1": "{dot}"}, texts={"GOAT": "{name}"}, attrs={"": "{...root}"})
P("TileDot", B, SIDE + ".1.0.0.1", "#0169CC")
P("SectionHeaderCount", B, SIDE + ".2", "Needs you", "label: ReactNode; count: ReactNode; root: object",
  texts={"Needs you": "{label}", "2": "{count}"}, attrs={"": "{...root}"})
P("SectionHeader", B, SIDE + ".5", "Bots", "label: ReactNode", texts={"Bots": "{label}"})
P("BotRowNeeds", B, SIDE + ".4", "Browser Hand", "face: ReactNode; dot: ReactNode; name: ReactNode; line: ReactNode; root: object",
  slots={"0.0.0": "{face}", "0.0.1": "{dot}"}, texts={"Browser Hand": "{name}", "Needs a Luma code": "{line}"}, attrs={"0": "{...root}"})
P("BotRowNeedsSelected", B, SIDE + ".3", "Reviewer", "face: ReactNode; dot: ReactNode; name: ReactNode; line: ReactNode; root: object",
  slots={"0.0.0": "{face}", "0.0.1": "{dot}"}, texts={"Reviewer": "{name}", "Your call on #7712": "{line}"}, attrs={"0": "{...root}"})
P("BotRow", B, SIDE + ".6", "Standup", "face: ReactNode; name: ReactNode; line: ReactNode; time: ReactNode; root: object",
  slots={"0.0.0": "{face}"}, texts={"Standup": "{name}", "Next 7:00 AM": "{line}", "Yesterday": "{time}"}, attrs={"0": "{...root}"})
P("RowDot", B, SIDE + ".4.0.0.1", "#F7F7F7 0px 0px 0px 2px")
P("RowDotSelected", B, SIDE + ".3.0.0.1", "#E8E8E8 0px 0px 0px 2px")

# Bot chat
P("ChatColumn", B, CHAT, "overflow: 'clip'", "transcript: ReactNode; composer: ReactNode", slots={"0": "{transcript}", "1": "{composer}"})
P("Transcript", B, CHAT + ".0", "Routine On PR", "children: ReactNode; root: object", slots={"0": "{children}"}, drop=["1", "2", "3"], attrs={"": "{...root}"})
P("RoutineLine", B, CHAT + ".0.0", "Routine On PR", "text: ReactNode", texts={"Routine On PR opened ran · 3:02 PM": "{text}"})
P("BotMessage", B, CHAT + ".0.1", "opencodex #7712", "text: ReactNode", slots={"0.0": "{text}"})
P("ChildRow", B, CHAT + ".0.2", "worked for", "text: ReactNode; root: object", texts={"Review #7712 · worked for 4m 12s": "{text}"}, attrs={"0": "{...root}"})
# Needs-you dock (docs/structure/70, owner rule 2026-11-29): the ask is one quiet line in the transcript; answering happens in
# the composer's top drawer (v1 panels, mounted by the app). The composer is one frame: drawer, a 1px line, input row.
P("AskedLine", B, CHAT + ".0.3", "Asked: Merge PR", "text: ReactNode; state: ReactNode",
  texts={"Asked: Merge PR #7712 into main?": "{text}", "· waiting": "{state}"})
P("Composer", B, CHAT + ".1", "Type your own answer", "drawer: ReactNode; input: ReactNode; plus: object; picker: ReactNode; send: ReactNode",
  slots={"0.0": "{drawer}", "0.1": "{drawer ? <ComposerDockLine /> : null}", "0.2.0.0": "{input}", "0.2.2": "{picker}", "0.2.3": "{send}"}, attrs={"0.2.1": "{...plus}"},
  # The board clips the frame to round the dock drawer; nothing in the drawer reaches the corners, and the clip would
  # cut off the model picker, which opens above the chip inside this frame.
  unstyle={"0": ["overflow: 'clip', "]})
P("ComposerDockLine", B, CHAT + ".1.0.1", "#ECECEC")
P("ModelChip", B, CHAT + ".1.0.2.2", "gpt-6.1-sol", "glyph: ReactNode; model: ReactNode; button: object",
  slots={"0": "{glyph}"}, texts={"gpt-6.1-sol": "{model}"}, attrs={"": "{...button}"})
# The plain composer's round send button (no open request), from the dock states board 2TLS-3.
P("ComposerSend", "2TLS-3", "0.0.1.1.2.1.2.3", "m5 12 7-7 7 7", "button: object", attrs={"": "{...button}"})

# Right panel (Overview)
P("Panel", B, PANEL, "borderLeftColor", "children: ReactNode", slots={"0": "{children}"}, drop=["1", "2", "3", "4"])
P("PanelHeader", B, PANEL + ".0", "Reviews PRs when they open", "face: ReactNode; name: ReactNode; purpose: ReactNode; edit: object",
  slots={"0.0": "{face}", "2": '<span {...edit} style={{ display: "flex" }}>{editIcon}</span>'},
  texts={"Reviewer": "{name}", "Reviews PRs when they open": "{purpose}"}, extra_props="editIcon: ReactNode")
P("PanelEditIcon", B, PANEL + ".0.2", "svg")
P("PanelTabs", B, PANEL + ".1", "Library", "home: object; library: object", attrs={"0": "{...home}", "1": "{...library}"})
P("PanelSection", B, PANEL + ".2", "Machines", "label: ReactNode; extra: ReactNode; children: ReactNode",
  texts={"Machines": "{label}"}, slots={"1": "{children}"}, drop=["2"], after={"0.0": "{extra}"})
P("PanelSectionCount", B, PANEL + ".3", "Tasks", "label: ReactNode; count: ReactNode; children: ReactNode",
  texts={"Tasks": "{label}", "3": "{count}"}, slots={"1": "{children}"}, drop=["2", "3"])
P("TaskRow", B, PANEL + ".3.2", "Review #7712", "icon: ReactNode; title: ReactNode; meta: ReactNode; root: object",
  slots={"0": "{icon}"}, texts={"Review #7712": "{title}", "Wicked · 4m 12s": "{meta}"}, attrs={"": "{...root}"})
P("TaskDoneIcon", B, PANEL + ".3.2.0", "svg")
P("TaskRunningIcon", B, PANEL + ".3.1.0", "svg")
P("RoutinesSection", B, PANEL + ".4", "Routines", "extra: ReactNode", drop=["1", "2"], after={"0.0": "{extra}"})

# FF-1: sidebar folded — narrower top-left group without the bell.
P("TopLeftCollapsed", "FF-1", "0.0.0.0", "176px", "lights: ReactNode; nav: ReactNode", slots={"0": "{lights}", "1": "{nav}"}, attrs={"": 'data-topleft=""'})
P("NavButtonsCollapsed", "FF-1", "0.0.0.0.1", "svg", "toggle: object; back: object; forward: object", attrs={"0": "{...toggle}", "1": "{...back}", "2": "{...forward}"})

# 12P-1: send-first — a message the host has not taken yet (outbox), with its status line.
P("SentMessage", "12P-1", CHAT + ".0.4", "Sent · GOAT starts when", "text: ReactNode; face: ReactNode; status: ReactNode; actions: ReactNode",
  texts={"#7712 빈 목록이면 이전 목록 유지하게 고쳐줘": "{text}", "Sent · GOAT starts when Wicked connects": "{status}"},
  slots={"0.1.0": "{face}"}, after={"0.1.1": "{actions}"})
# U8-1: machine asleep (machines are Planned; the card renders only in the U8-1 verification scene).
P("AsleepCard", "U8-1", PANEL + ".2", "asleep", "wake: object; other: object", attrs={"1.0": "{...wake}", "1.1": "{...other}"})


# 2PU-1: new bot dialog (live: create_bot).
NB = "0.0.0"
P("NewBotBackdrop", "2PU-1", "0.0", "#F2F2F3", "children: ReactNode; root: object", slots={"0": "{children}"}, attrs={"": "{...root}"})
# The board's "GOAT horns and snout" row (node 2) is dropped: member bots never wear horns (owner FACE FINAL, PRD b794ff3).
P("NewBotDialog", "2PU-1", NB, "New bot", "preview: ReactNode; shuffle: object; upload: object; close: object; nameInput: ReactNode; purposeInput: ReactNode; shapes: ReactNode; colors: ReactNode; cancel: object; create: object; error: ReactNode",
  slots={"1.0.0.0": "{preview}", "1.1.0.1.0": "{nameInput}", "1.1.1.1.0": "{purposeInput}", "3.1": "{shapes}", "4.1": "{colors}"}, drop=["2"],
  attrs={"0.1": "{...close}", "1.0.1.0": "{...shuffle}", "1.0.1.1": "{...upload}", "5.0": "{...cancel}", "5.1": "{...create}", "": 'role="dialog" aria-modal="true" aria-label="New bot"'},
  before={"5.0": "{error}"})
P("ShapeGrid", "2PU-1", NB + ".3.1", "flexWrap", "children: ReactNode", slots={"0": "{children}"}, drop=[str(i) for i in range(1, 12)])
P("ShapeOption", "2PU-1", NB + ".3.1.0", "#F7F7F8", "face: ReactNode; root: object", slots={"0": "{face}"}, attrs={"": "{...root}"})
P("ShapeOptionSelected", "2PU-1", NB + ".3.1.1", "1.5px inset", "face: ReactNode; root: object", slots={"0": "{face}"}, attrs={"": "{...root}"})
P("ColorRow", "2PU-1", NB + ".4.1", "gap: '14px'", "children: ReactNode", slots={"0": "{children}"}, drop=[str(i) for i in range(1, 11)])
P("ColorOption", "2PU-1", NB + ".4.1.0", "30px", "swatch: ReactNode; root: object", slots={"0": "{swatch}"}, attrs={"": "{...root}"})
P("ColorOptionSelected", "2PU-1", NB + ".4.1.8", "3.5px", "swatch: ReactNode; root: object", slots={"0": "{swatch}"}, attrs={"": "{...root}"})

# 25D-0: worker thread opened in the right panel (replaces the Overview).
TP = "0.0.1.1.1.0.1"
P("ThreadPanel", "25D-0", TP, "Go to thread", "back: object; open: object; close: object; title: ReactNode; meta: ReactNode; body: ReactNode; openTag: ReactNode",
  attrs={"0.0": "{...back}", "1.0": 'data-panel-title=""', "0.1.0": "{...open}", "0.1.1": "{...close}"}, drop=["0.1.0.1", "4", "5"],
  slots={"3": "{body}"}, before={"0.1.0": "{openTag}"},
  texts={"Review #7712": "{title}", "Done · 4m 12s · gpt-6.1-sol · Wicked": "{meta}"})
P("PanelUserBubble", "25D-0", TP + ".3", "Review opencodex", "text: ReactNode", texts={"Review opencodex #7712 when it opens. Run the tests.": "{text}"})
P("PanelAnswer", "25D-0", TP + ".5", "81", "text: ReactNode", slots={"0.0": "{text}"})


# Thread mode (T0 1N65-1, T1 1NEM-1, T4 1OXX-1): boards redrawn from GOAT v1 code (origin/dev 916b5ccc).
T1 = "1NEM-1"
TL = "0.0.1.0.0.0"      # timeline column
TC = "0.0.1.0.1"        # composer
TSB = "0.0.4.1"         # sidebar column
TLIST = TSB + ".2.0"
# ThreadFrame: hand-owned in apps/web/src/threads/ThreadFrame.tsx since the thread boards were redrawn from v1 (frozen copy).
P("ThreadTrafficLights", T1, "0.0.3", "#FF5F57")
P("ThreadMain", T1, "0.0.1.0", "justifyContent: 'space-between'", "timeline: ReactNode; composer: ReactNode", slots={"0.0": "{timeline}", "1": "{composer}"})
P("Timeline", T1, TL, "maxWidth: '672px'", "children: ReactNode; root: object", slots={"1": "{children}"}, drop=[str(i) for i in range(2, 10)], attrs={"": "{...root}"})
P("TlUser", T1, TL + ".1", "The sidebar flickers", "text: ReactNode", texts={"The sidebar flickers when I switch threads quickly. Can you find out why and fix it?": "{text}"})
P("TlFold", T1, TL + ".2", "Worked for", "label: ReactNode; root: object; open: boolean", texts={"Worked for 4m 12s": "{label}"}, attrs={"0.0.0": "{...root}"})
P("TlRowExplored", T1, TL + ".3", "Explored", "text: ReactNode", texts={"Explored 3 files, 2 searches": "{text}"})
P("TlRowEdited", T1, TL + ".4", "Edited Sidebar.tsx", "text: ReactNode; add: ReactNode; del: ReactNode", texts={"Edited Sidebar.tsx": "{text}", "+118": "{add}", "-22": "{del}"})
P("TlRowRan", T1, TL + ".5", "Ran bun run typecheck", "text: ReactNode", texts={"Ran bun run typecheck": "{text}"})
P("TlRowFailed", T1, TL + ".6", "Failed bun test", "text: ReactNode", texts={"Failed bun test sidebar.test.ts": "{text}"})
P("TlAnswer", T1, TL + ".7", "The flicker came from", "text: ReactNode", slots={"0.0.0.0": "{text}"})
P("TlWorking", T1, TL + ".8", "Working for", "label: ReactNode", texts={"Working for 22s": "{label}"})
P("TlRowRunning", T1, TL + ".9", "Running bun test", "text: ReactNode", texts={"Running bun test sidebar.test.ts": "{text}"})
# picker: the model chip node is a slot so the thread view can host v1's ProviderModelPicker (P2-M, board 1QM8-2);
# ThreadModelChip draws the board's chip until it does.
# drawer: the needs-you dock, the composer's top drawer inside the frame above the input (docs/structure/70, board 2TLS-3).
# ThreadComposer, ComposerSpinner: retired; the thread composer renders from v1 (seam goat2/composer/V1ThreadComposer.tsx, gap G5).
# Icon slots: the boards draw Paper stand-in shapes (solid squares/circles) where v1 draws a real icon; the app passes the
# v1 icon (ProviderGlyph for the provider mark, GoatWordmark for the GOAT mark). check_placeholders fails on any left.
P("ThreadModelChip", T1, TC + ".0.0.0.1.1.3", "GPT-5.5", "icon: ReactNode; label: ReactNode; button: object", texts={"GPT-5.5": "{label}"}, slots={"0": "{icon}"}, attrs={"": "{...button}"})
P("ComposerStop", T1, TC + ".0.0.0.1.2", "svg", "button: object", attrs={"0": "{...button}"})
P("ThreadHeader", T1, "0.0.2.0", "api-server", "icon: ReactNode; project: ReactNode; title: ReactNode", slots={"0.0.0.0.0": "{icon}"}, texts={"api-server": "{project}", "Refactor billing webhooks": "{title}"})
P("ThreadSidebarCol", T1, TSB, "Priority (2)", "top: ReactNode; search: ReactNode; list: ReactNode", slots={"0": "{top}", "1": "{search}", "2": "{list}"})
# ThreadSidebarTop: retired; the thread sidebar top bar renders from v1 (seam goat2/ThreadSidebarTopBar.tsx).
P("ThreadList", T1, TLIST, "Priority (2)", "children: ReactNode", slots={"0": "{children}"}, drop=[str(i) for i in range(1, 11)])
P("TlsSection", T1, TLIST + ".0", "Priority (2)", "label: ReactNode", texts={"Priority (2)": "{label}"})
P("TlsSectionThreads", T1, TLIST + ".3", "Threads", "label: ReactNode", texts={"Threads": "{label}"})
P("TlsRow", T1, TLIST + ".6", "Update onboarding copy", "icon: ReactNode; title: ReactNode; status: ReactNode; project: ReactNode; right: ReactNode; root: object",
  slots={"0.0.0.0": "{icon}", "0.0.0.2": "{status}", "0.0.1.1": "{right}"}, texts={"Update onboarding copy": "{title}", "web-dashboard": "{project}"}, attrs={"0": "{...root}"})
P("TlsRowSelected", T1, TLIST + ".4", "Refactor billing webhooks", "icon: ReactNode; title: ReactNode; status: ReactNode; project: ReactNode; right: ReactNode; root: object",
  slots={"0.0.0.0": "{icon}", "0.0.0.2": "{status}", "0.0.1.1": "{right}"}, texts={"Refactor billing webhooks": "{title}", "api-server": "{project}"}, attrs={"0": "{...root}"})
P("TlsApproval", T1, TLIST + ".1.0.0.0.2", "Approval", "label: ReactNode", texts={"Approval": "{label}"})
P("TlsInput", T1, TLIST + ".2.0.0.0.2", "Input", "label: ReactNode", texts={"Input": "{label}"})
P("TlsDot", T1, TLIST + ".4.0.0.0.2", "")
P("TlsFailed", T1, TLIST + ".5.0.0.0.2", "svg")
P("TlsPr", T1, TLIST + ".4.0.0.1.1", "#128", "num: ReactNode", texts={"#128": "{num}"})
P("TlsMachine", T1, TLIST + ".1.0.0.1.1", "MBP", "name: ReactNode", texts={"MBP": "{name}"})
P("TlsWorkingHeader", T1, TLIST + ".8", "Working", "count: ReactNode; root: object", texts={"2": "{count}"}, attrs={"": "{...root}"})
# avatar: the board's fixed blue "A" tile stands in for v1's ProjectFavicon (ProjectMonogram from the project name).
P("TlsWorkingRow", T1, TLIST + ".9", "Investigate memory", "avatar: ReactNode; title: ReactNode; time: ReactNode; root: object", texts={"Investigate memory leak in worker": "{title}", "2m": "{time}"}, slots={"0.0.0": "{avatar}"}, attrs={"0": "{...root}"})
P("TlsSpacer", T1, TLIST + ".7", "")
P("UpdatingLine", "1N65-1", "0.0.2.1.1", "Updating", "text: ReactNode", texts={"Updating · 3 of 5 machines": "{text}"})

QB = "0.0.1.0.1.0.0.0"
P("QueueBanner", "1OXX-1", QB, "Queued", "count: ReactNode; rows: ReactNode; header: object", texts={"1": "{count}"}, slots={"0.2": "{rows}"}, attrs={"0.1": "{...header}"})
P("QueueRow", "1OXX-1", QB + ".0.2", "Also add a regression", "text: ReactNode; grip: object; edit: object; steer: object; remove: object; steerLabel: ReactNode",
  texts={"Also add a regression test for the sidebar key change": "{text}", "Steer": "{steerLabel}"},
  attrs={"0.0": "{...grip}", "0.2.0": "{...edit}", "0.2.1": "{...steer}", "0.2.2": "{...remove}"})

# Hand edits kept on top of the boards (owner rule 2026-12-01, dark-mode fix 6c24a11): theme tokens wrap board colours as
# var(--goat2-*, <board value>) so html.dark can switch them. They live in paper-parts.d/overlay.json, one entry per
# changed quoted value (part, the board's value, which occurrence of it in the part, its replacement), and every
# generation applies them, so regenerating keeps them. A board change that moves a value makes the generator stop and
# name the part (check the board, then --overlay-from). --check fails when parts.tsx is not what generation gives.
OVERLAY_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "paper-parts.d", "overlay.json")
QUOTED = re.compile(r"'[^'\n]*'|\"[^\"\n]*\"")

def part_blocks(text):
    marks = list(re.finditer(r"^export function (\w+)", text, re.M))
    return {m.group(1): (m.start(), marks[i + 1].start() if i + 1 < len(marks) else len(text)) for i, m in enumerate(marks)}

def quoted(block):
    return [(m.start(), m.end(), m.group(0)) for m in QUOTED.finditer(block)]

def build_overlay(raw, cur):
    raw_blocks, cur_blocks = part_blocks(raw), part_blocks(cur)
    if set(raw_blocks) != set(cur_blocks):
        sys.exit("paper-parts: parts.tsx and the generated parts list different parts: " + ", ".join(sorted(set(raw_blocks) ^ set(cur_blocks))))
    if raw[:min(raw_blocks.values())[0]] != cur[:min(cur_blocks.values())[0]]:
        sys.exit("paper-parts: parts.tsx has a hand edit above the first part")
    entries = []
    for name, (s, e) in raw_blocks.items():
        a = raw[s:e]; b = cur[cur_blocks[name][0]:cur_blocks[name][1]]
        if a == b: continue
        if QUOTED.sub("''", a) != QUOTED.sub("''", b):
            sys.exit(f"paper-parts: {name} has a hand edit outside quoted values; only values may differ from the board")
        seen = {}
        for (_, _, va), (_, _, vb) in zip(quoted(a), quoted(b)):
            n = seen.get(va, 0); seen[va] = n + 1
            if va != vb: entries.append({"part": name, "find": va, "nth": n, "replace": vb})
    return entries

def apply_overlay(raw, entries):
    blocks = part_blocks(raw); by_part = {}
    for e in entries: by_part.setdefault(e["part"], []).append(e)
    out = raw
    for name in sorted(by_part, key=lambda n: -blocks.get(n, (0, 0))[0]):
        if name not in blocks: sys.exit(f"paper-parts: overlay names part {name}, which is no longer generated")
        s, e = blocks[name]; block = out[s:e]; values = quoted(block); where = {}
        for i, (_, _, v) in enumerate(values): where.setdefault(v, []).append(i)
        swap = {}
        for en in by_part[name]:
            at = where.get(en["find"], [])
            if en["nth"] >= len(at):
                sys.exit(f"paper-parts: overlay for {name} no longer matches the board ({en['find']} #{en['nth']}); check the board change, then run --overlay-from")
            swap[at[en["nth"]]] = en["replace"]
        pieces, last = [], 0
        for i, (x, y, _) in enumerate(values):
            if i in swap: pieces += [block[last:x], swap[i]]; last = y
        pieces.append(block[last:]); out = out[:s] + "".join(pieces) + out[e:]
    return out

def load_overlay():
    return json.load(open(OVERLAY_FILE)) if os.path.exists(OVERLAY_FILE) else []

def generate_with_overlay(d):
    return apply_overlay(generate(d) + "\n", load_overlay())

def check_overlay(parts_tsx):
    cur = read_joined(parts_tsx)
    blocks = part_blocks(cur)
    entries = load_overlay()
    by_part = {}
    for en in entries:
        name = en["part"]
        by_part.setdefault(name, []).append(en)
        if name not in blocks:
            sys.exit(f"paper-parts: overlay entry targets missing function {name} in {parts_tsx}")
        s, e = blocks[name]
        if en["replace"] not in cur[s:e]:
            sys.exit(f"paper-parts: overlay replacement {en['replace']} missing from {name} in {parts_tsx}")
    frozen_src = open(FROZEN_FILE).read()
    frozen_names = re.findall(r"^// frozen-config (\w+):", frozen_src, re.M)
    part_frozen = [(name, board, path, anchor, props, opts) for name, board, path, anchor, props, opts in PARTS if board in FROZEN_BOARDS]
    expected_frozen_names = [p[0] for p in part_frozen]
    if set(frozen_names) != set(expected_frozen_names):
        diff = ", ".join(sorted(set(frozen_names) ^ set(expected_frozen_names)))
        sys.exit(f"paper-parts: frozen parts in {FROZEN_FILE} do not match PARTS: {diff}")
    for name, board, path, anchor, props, opts in part_frozen:
        blk = frozen_block(name, board, path, frozen_config(anchor, props, opts))
        expected = apply_overlay(blk, by_part.get(name, []))
        if name not in blocks:
            sys.exit(f"paper-parts: frozen part {name} is missing from {parts_tsx}")
        if expected not in cur:
            sys.exit(f"paper-parts: frozen part {name} in {parts_tsx} does not match {FROZEN_FILE} + overlay")
    return len(entries), len(part_frozen)

def read_text(path):
    return open(path, encoding="utf-8", newline="\n").read()

def line_count(text):
    if text == "":
        return 0
    lines = text.count("\n")
    return lines if text.endswith("\n") else lines + 1

def refuse_over_1000(label, text):
    n = line_count(text)
    if n > MAX_PART_LINES:
        sys.exit(f"paper-parts: {label} is {n} lines (limit {MAX_PART_LINES})")
    return n

def split_monolith(text):
    """Split one parts text into the preamble and (index, board, exact bytes) segments."""
    if BARREL_MARK in text or BODY_MARK in text or "// @paper-parts-segment " in text:
        sys.exit("paper-parts: the parts text already contains split markers")
    marks = list(BOARD_MARK.finditer(text))
    funcs = list(re.finditer(r"^export function \w+", text, re.M))
    if not marks or len(marks) != len(funcs):
        sys.exit(f"paper-parts: {len(funcs)} parts but {len(marks)} board comments immediately above export function")
    for mark, func in zip(marks, funcs):
        if func.start() != mark.end():
            sys.exit("paper-parts: a part is not immediately preceded by its board comment")
    preamble = text[:marks[0].start()]
    segments = []
    for i, mark in enumerate(marks):
        end = marks[i + 1].start() if i + 1 < len(marks) else len(text)
        board = mark.group(1)
        if not BOARD_FILE_NAME.match(board):
            sys.exit(f"paper-parts: board id {board!r} cannot be a file name")
        segments.append((i, board, text[mark.start():end]))
    return preamble, segments

def header_for(board, blobs):
    lines = [
        f"// @paper-parts board {board}",
        "/* eslint-disable -- generated board slice, joined back into one parts text */",
    ]
    if re.search(r"\bReactNode\b", blobs):
        lines.append('import type { ReactNode } from "react";')
    if re.search(r"\bEl\b", blobs):
        lines.append('import type { El } from "../parts.tsx";')
    lines.append("")
    return "\n".join(lines) + "\n" + BODY_MARK

def board_sources(segments):
    grouped = {}
    order = []
    for idx, board, blob in segments:
        if board not in grouped:
            order.append(board)
            grouped[board] = []
        grouped[board].append((idx, blob))
    files = {}
    for board in order:
        segs = grouped[board]
        blobs = "".join(blob for _, blob in segs)
        body = "".join(f"// @paper-parts-segment {idx}\n{blob}" for idx, blob in segs)
        files[board] = header_for(board, blobs) + body
    return order, files

def join_parts(preamble, files):
    found = {}
    for board, src in files.items():
        _head, sep, body = src.partition(BODY_MARK)
        if sep == "" or BODY_MARK in body:
            sys.exit(f"paper-parts: {board} should contain the split body mark once")
        bits = SEGMENT_MARK.split(body)
        if bits[0] != "":
            sys.exit(f"paper-parts: {board} has bytes before its first segment")
        if len(bits) < 3:
            sys.exit(f"paper-parts: {board} has no segments")
        for num, blob in zip(bits[1::2], bits[2::2]):
            idx = int(num)
            if idx in found:
                sys.exit(f"paper-parts: duplicate segment {idx}")
            found[idx] = blob
    if sorted(found) != list(range(len(found))):
        sys.exit("paper-parts: segment indexes are not 0..n-1")
    return preamble + "".join(found[i] for i in range(len(found)))

def render_barrel(preamble, order):
    exports = "".join(f'export * from "./parts/{board}.tsx";\n' for board in order)
    return preamble + BARREL_MARK + exports

def load_split(path):
    text = read_text(path)
    if text.count(BARREL_MARK) != 1:
        sys.exit(f"paper-parts: {path} should contain the barrel mark once")
    preamble, rest = text.split(BARREL_MARK, 1)
    order = re.findall(r'^export \* from "\./parts/([^"/]+)\.tsx";\n', rest, re.M)
    if "".join(f'export * from "./parts/{board}.tsx";\n' for board in order) != rest:
        sys.exit(f"paper-parts: {path} has text other than board re-exports after the barrel mark")
    if len(order) != len(set(order)):
        sys.exit("paper-parts: the barrel lists a board more than once")
    sub = os.path.join(os.path.dirname(os.path.abspath(path)), "parts")
    if not os.path.isdir(sub):
        sys.exit(f"paper-parts: missing board directory for {path}")
    names = sorted(name for name in os.listdir(sub) if name.endswith(".tsx"))
    expect = sorted(board + ".tsx" for board in order)
    if names != expect:
        sys.exit("paper-parts: apps/web/src/paper/parts does not match the barrel (" + ", ".join(sorted(set(names) ^ set(expect))) + ")")
    files = {board: read_text(os.path.join(sub, board + ".tsx")) for board in order}
    return preamble, files, order

def read_joined(path):
    """The one parts text. A barrel is joined; a file that still contains export function is already that text."""
    text = read_text(path)
    if BARREL_MARK not in text:
        if re.search(r"^export function ", text, re.M):
            return text
        sys.exit(f"paper-parts: {path} is neither a parts barrel nor a monolithic parts file")
    preamble, files, _order = load_split(path)
    return join_parts(preamble, files)

def write_parts(text, barrel_path):
    preamble, segments = split_monolith(text)
    order, files = board_sources(segments)
    if join_parts(preamble, files) != text:
        sys.exit("paper-parts: refusing to write; split/join is not byte-identical")
    barrel = render_barrel(preamble, order)
    counts = {}
    for board in order:
        counts[board] = refuse_over_1000(f"apps/web/src/paper/parts/{board}.tsx", files[board])
    refuse_over_1000("apps/web/src/paper/parts.tsx", barrel)
    sub = os.path.join(os.path.dirname(os.path.abspath(barrel_path)), "parts")
    os.makedirs(sub, exist_ok=True)
    keep = {board + ".tsx" for board in order}
    for name in os.listdir(sub):
        if name.endswith(".tsx") and name not in keep:
            os.remove(os.path.join(sub, name))
    for board, content in files.items():
        open(os.path.join(sub, board + ".tsx"), "w", encoding="utf-8", newline="\n").write(content)
    open(barrel_path, "w", encoding="utf-8", newline="\n").write(barrel)
    return order, counts

def check_split(path):
    disk = read_text(path)
    if BARREL_MARK in disk:
        preamble, files, order = load_split(path)
        joined = join_parts(preamble, files)
        preamble2, segments = split_monolith(joined)
        order2, files2 = board_sources(segments)
        barrel2 = render_barrel(preamble2, order2)
        if preamble2 != preamble or files2 != files or order2 != order or barrel2 != disk or join_parts(preamble2, files2) != joined:
            sys.exit("paper-parts: on-disk board files are not the split of the joined parts text")
    else:
        preamble, segments = split_monolith(disk)
        order, files = board_sources(segments)
        if join_parts(preamble, files) != disk:
            sys.exit("paper-parts: split/join is not byte-identical")
    pieces = []
    for board in order:
        pieces.append(f"{board} {refuse_over_1000('apps/web/src/paper/parts/' + board + '.tsx', files[board])}")
    barrel = disk if BARREL_MARK in disk else render_barrel(preamble, order)
    pieces.append(f"parts.tsx {refuse_over_1000('apps/web/src/paper/parts.tsx', barrel)}")
    print("paper-parts: split/join byte-identical (" + ", ".join(pieces) + ")")

USAGE = (
    "usage:\n"
    "  scripts/paper-parts.py <exports-dir>\n"
    "      write apps/web/src/paper/parts/<board>.tsx and the parts.tsx barrel\n"
    "  scripts/paper-parts.py --tree <board.jsx> [maxDepth]\n"
    "  scripts/paper-parts.py --freeze <parts.tsx>\n"
    "  scripts/paper-parts.py --overlay-from <parts.tsx> <exports-dir>\n"
    "  scripts/paper-parts.py --check <parts.tsx> <exports-dir>\n"
    "  scripts/paper-parts.py --check-overlay <parts.tsx>\n"
    "  scripts/paper-parts.py --check-split <parts.tsx>\n"
    "  scripts/paper-parts.py --print-join <parts.tsx>\n"
    "  scripts/paper-parts.py --write-split <parts.tsx>\n"
    "\n"
    "Generation builds one parts text. Plain generation writes it split by board\n"
    "(apps/web/src/paper/parts/<board>.tsx, each with an import header) and rewrites\n"
    "apps/web/src/paper/parts.tsx as a barrel. Joining strips those headers and the\n"
    "barrel re-exports and returns that one text byte for byte. --check,\n"
    "--check-overlay, --overlay-from and --freeze read the joined text."
)

def require_exports_dir(argv, idx):
    if len(argv) <= idx or not argv[idx] or argv[idx].startswith("-"):
        sys.exit(f"paper-parts: an explicit Paper export directory argument is required\n{USAGE}")
    d = argv[idx]
    if not os.path.isdir(d):
        sys.exit(f"paper-parts: export directory not found: {d}")
    return d

if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(f"paper-parts: missing arguments\n{USAGE}")
    cmd = sys.argv[1]
    if cmd == "--tree":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --tree requires <board.jsx>\n{USAGE}")
        outline(sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else 6)
    elif cmd == "--freeze":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --freeze requires <parts.tsx>\n{USAGE}")
        freeze(sys.argv[2])
    elif cmd == "--overlay-from":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --overlay-from requires <parts.tsx> <exports-dir>\n{USAGE}")
        exports = require_exports_dir(sys.argv, 3)
        raw = generate(exports) + "\n"; cur = read_joined(sys.argv[2]); entries = build_overlay(raw, cur)
        if apply_overlay(raw, entries) != cur: sys.exit("paper-parts: the overlay does not reproduce " + sys.argv[2])
        open(OVERLAY_FILE, "w").write(json.dumps(entries, indent=1, ensure_ascii=False) + "\n")
        print(f"paper-parts: {len(entries)} overlay entries in {OVERLAY_FILE}")
    elif cmd == "--check":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --check requires <parts.tsx> <exports-dir>\n{USAGE}")
        exports = require_exports_dir(sys.argv, 3)
        if generate_with_overlay(exports) != read_joined(sys.argv[2]):
            sys.exit(f"paper-parts: {sys.argv[2]} is not what the boards + overlay generate (hand edit? run --overlay-from, or regenerate)")
        print("paper-parts: parts.tsx matches the boards + overlay")
    elif cmd == "--check-overlay":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --check-overlay requires <parts.tsx>\n{USAGE}")
        n_entries, n_frozen = check_overlay(sys.argv[2])
        print(f"paper-parts: parts.tsx matches overlay ({n_entries} entries) and frozen parts ({n_frozen} parts)")
    elif cmd == "--check-split":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --check-split requires <parts.tsx>\n{USAGE}")
        check_split(sys.argv[2])
    elif cmd == "--print-join":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --print-join requires <parts.tsx>\n{USAGE}")
        sys.stdout.write(read_joined(sys.argv[2]))
    elif cmd == "--write-split":
        if len(sys.argv) < 3:
            sys.exit(f"paper-parts: --write-split requires <parts.tsx>\n{USAGE}")
        order, counts = write_parts(read_joined(sys.argv[2]), sys.argv[2])
        print("paper-parts: wrote " + ", ".join(f"{board} {counts[board]}" for board in order))
    elif cmd.startswith("-"):
        sys.exit(f"paper-parts: unknown option {cmd}\n{USAGE}")
    else:
        exports = require_exports_dir(sys.argv, 1)
        order, counts = write_parts(generate_with_overlay(exports), DEFAULT_BARREL)
        print("paper-parts: wrote apps/web/src/paper/parts.tsx and apps/web/src/paper/parts/<board>.tsx (" + ", ".join(f"{board} {counts[board]}" for board in order) + ")")
