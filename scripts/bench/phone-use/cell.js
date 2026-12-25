// The measured part of scripts/bench-phone-use.ts: the body of one goat_screen_run cell. BENCH comes from the runner,
// which prints it above this text. The mock run and the Rust cell test run this same text, so what is tested is what
// a phone runs. It names no device and returns no screen content, only step names, times and error codes.
const phone = await screen.phone(BENCH.deviceId);
const samples = [];
const codeOf = (error) => (typeof error?.code === "string" && /^[a-z0-9_]{1,64}$/.test(error.code) ? error.code : "error");
const FAILED = ["refused", "failed", "suspected_noop"];
const cellStart = Date.now();
let measuredStart = cellStart;
let failuresInARow = 0;
let stopped = null;
if (BENCH.input) await phone.claimControl();
try {
  for (let round = -BENCH.warmup; round < BENCH.iterations && stopped === null; round++) {
    if (round === 0) measuredStart = Date.now();
    for (const step of BENCH.steps) {
      if (Date.now() - cellStart >= BENCH.budgetMs) stopped = "budget";
      if (failuresInARow >= 3) stopped = "failures";
      if (stopped !== null) break;
      const start = Date.now();
      const sample = { step: step.name, ms: 0, ok: true };
      try {
        const reply = await phone[step.method](...step.args);
        sample.ms = Date.now() - start;
        if (reply?.ok === false || FAILED.includes(reply?.verdict)) {
          sample.ok = false;
          sample.code = codeOf(reply);
        } else if (reply?.verdict === "unverifiable") sample.unconfirmed = true;
      } catch (error) {
        sample.ms = Date.now() - start;
        sample.ok = false;
        sample.code = codeOf(error);
      }
      failuresInARow = sample.ok ? 0 : failuresInARow + 1;
      if (round >= 0) samples.push(sample);
    }
  }
} finally {
  if (BENCH.input) await phone.releaseControl().catch(() => {});
}
return { schema: "goat2.phone-bench-samples/1", source: BENCH.source, config: BENCH.config, wallMs: Date.now() - measuredStart, stopped, samples };
