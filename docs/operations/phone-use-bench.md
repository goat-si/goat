# Phone Use benchmark

`scripts/bench-phone-use.ts` measures how long each kind of `screen.phone()` call takes and how many steps run per
second. GOAT runs the measured part as a `goat_screen_run` cell, so every guard of Phone Use applies and the script
needs no token.

## Without a phone
```sh
node scripts/bench-phone-use.ts --dry-run   # the plan and the number of calls
node scripts/bench-phone-use.ts --mock      # the same cell against a fake phone; one seed gives one report
node --test scripts/bench-phone-use.test.ts
```
Mock numbers check the script. They say nothing about a phone.

## With a phone
1. `node scripts/bench-phone-use.ts --cell` prints the cell. It only reads: describe, observe, observe with a picture.
   Add `--input --app <bundle or package ID>` to also open that app, swipe up and down, run a batch and press Home.
   Choose an app in which a swipe changes nothing.
2. Run the cell with `goat_screen_run` and `limits: {"cellWallMs": 120000}`, and save the JSON it returns.
3. `node scripts/bench-phone-use.ts --samples run.json --out before.json`
4. After the change, repeat it and add `--compare before.json`.

A cell holds at most 64 calls. For more rounds run the cell several times and pass each result with `--samples`.

## Reading the report
- Times are in ms, measured inside the cell, so they include GOAT's checks. The clock has a resolution of 1 ms.
- p50 and p95 are measured values (nearest rank). With the default 5 rounds p95 is the slowest one.
- Failed calls are counted by error code and are left out of the times and of the steps per second.
- `unconfirmed` counts calls that were sent without proof of their effect.
- `INCOMPLETE` means that a cell stopped early, after 100 s or three failures in a row.
- A report holds no device ID and no screen content.
