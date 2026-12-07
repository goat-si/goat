# Windows nightly follow-up

Base: `5f162926ca24e12033923397bbe133a2a664d2cd`.

## Plan

- Exercise the published desktop and service installers on the authorized nightly update. Verify installed desktop metadata and the executable of the running scheduled host independently.
- Count Pen processes and compare creation times with parent lifetimes. Identify ownership of supervisor and mesh children before changing teardown. Add a failing-first child-lifetime regression. Test the fleet timeout independently of the process count.
- Trace first-thread engine selection, fx release assembly and PowerShell launches. Verify packaged file presence and observe visible windows from a scratch host. Record netsh, icacls, curl and console-host roles from source and runtime.
- Normalize shell working directories at the Windows terminal boundary. Cover drive, UNC and non-verbatim inputs. Correct Unix-only tests and compile the affected Windows targets.
- Record installer signing and download provenance observations for the signing owner. Preserve the pre-24H2 startup-flash P1.
- Run Terra review, local checks and exact-head fast CI. Keep the PR open if an unrelated private dependency blocks CI.

## Deployment observations

The initial Windows service ran nightly 20261207.2 and was the ancestor of this agent. There were 23 Pen processes from that release and one from 20261207.1. The signed-in user's desktop uninstall entry reports 20261207.3 after the checksum-verified official installer exited successfully. The official server script installed the checked archive for 20261207.3. That published release predates #4136 and #4150.

NOT RUN: candidate tests and integration checks.
