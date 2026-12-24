---- MODULE WorktreePathGuard ----
\* Which path text may name something in a repository, and which absolute path is a managed worktree. The model walks every
\* accepted path folder by folder and checks that it never steps above the root.
\* Rust: crates/goat2-state-kernels/src/worktree_path_guard.rs
EXTENDS Integers, Sequences, FiniteSets
CONSTANTS MaxParts
VARIABLES names, out,
          asked \* the last question

vars == <<names, out, asked>>
Kinds == {"skip", "name", "parent", "dots_only", "drive", "git"}
Refusal == [parent |-> "traversal", dots_only |-> "dots_only", drive |-> "drive_prefix", git |-> "git_directory"]
Count(kinds, set) == Cardinality({i \in DOMAIN kinds : kinds[i] \in set})

RelativeVerdict(lead, backslash, kinds) ==
  LET bad == {i \in DOMAIN kinds : kinds[i] \notin {"skip", "name"}} IN
  IF backslash THEN "backslash"
  ELSE IF lead = "home" THEN "home_relative"
  ELSE IF lead = "absolute" THEN "absolute"
  ELSE IF bad # {} THEN Refusal[kinds[CHOOSE i \in bad : \A j \in bad : i <= j]]
  ELSE IF Count(kinds, {"name"}) = 0 THEN "empty"
  ELSE "accepted"

ManagedVerdict(absolute, root, candidate) ==
  LET has(path) == \E i \in DOMAIN path : path[i] = ".." IN
  IF ~absolute THEN "not_absolute"
  ELSE IF has(root) \/ has(candidate) THEN "traversal"
  ELSE IF root = <<>> THEN "filesystem_root"
  ELSE IF Len(candidate) < Len(root) \/ SubSeq(candidate, 1, Len(root)) # root THEN "outside_root"
  ELSE IF Len(candidate) # Len(root) + 2 THEN "wrong_depth"
  ELSE "managed"

Relative(lead, backslash, kinds) ==
  /\ out' = RelativeVerdict(lead, backslash, kinds)
  /\ names' = IF out' = "accepted" THEN Count(kinds, {"name"}) ELSE 0
  /\ asked' = [lead |-> lead, kinds |-> kinds]

Managed(absolute, root, candidate) ==
  /\ out' = ManagedVerdict(absolute, root, candidate)
  /\ names' = IF out' = "managed" THEN 2 ELSE 0
  /\ asked' = [root |-> root, candidate |-> candidate]

UpTo(set, n) == UNION {[1..k -> set] : k \in 0..n}
Init == names = 0 /\ out = "ok" /\ asked = <<>>
\* Every question is asked once, from the start.
Next ==
  /\ asked = <<>>
  /\ \/ \E lead \in {"none", "home", "absolute"}, b \in BOOLEAN, kinds \in UpTo(Kinds, MaxParts) : Relative(lead, b, kinds)
     \/ \E a \in BOOLEAN, root \in UpTo({"r", "s", ".."}, 2), c \in UpTo({"r", "s", ".."}, 5) : Managed(a, root, c)
Spec == Init /\ [][Next]_vars

Post == [names |-> names]

\* A file system opens the parts in order. A part of only dots may mean the folder above.
DepthAfter(kinds, i) ==
  LET head == SubSeq(kinds, 1, i) IN Count(head, {"name", "git"}) - Count(head, {"parent", "dots_only"})
NoTraversal ==
  out = "accepted" =>
    /\ asked.lead = "none"
    /\ \A i \in DOMAIN asked.kinds : DepthAfter(asked.kinds, i) >= 0 /\ asked.kinds[i] # "drive"
    /\ DepthAfter(asked.kinds, Len(asked.kinds)) >= 1
NoGitDirectory == out = "accepted" => \A i \in DOMAIN asked.kinds : asked.kinds[i] # "git"
ManagedIsTwoLevels ==
  out = "managed" => \E a, b \in {"r", "s"} : asked.root # <<>> /\ asked.candidate = asked.root \o <<a, b>>
====
