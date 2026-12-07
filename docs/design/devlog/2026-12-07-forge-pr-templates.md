# PR template selection

## Goal
Offer committed PR templates from the selected base tree when creating a pull request.

## Work in progress
The branch factors GitHub template discovery into a bounded list of committed regular blobs,
preserving automatic template selection. It is not yet exposed by the host or connected to the
create dialog. Template selection, generated and manual bodies, wire capability and browser
coverage remain to be implemented. The choices test has not yet been run failing-first.

## Verification
NOT RUN: Cargo tests and checks; the machine's load exceeded the lane's limit of 16 during the
work. NOT RUN: helper, host handler and browser tests, screenshot, typecheck, ratchets and clippy.
