// Adapted from apps/desktop/src/updates/automaticDownloadRetry.ts:1-25 @ 916b5ccc1b2.
export interface RetryState { errorContext?: string | null; message?: string | null }
export interface RetryResult<T extends RetryState> { accepted: boolean; state: T }
export async function downloadWithNetworkRetry<T extends RetryState>(
  download: (retryOf?: T) => Promise<RetryResult<T>>,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
): Promise<void> {
  let attempt = await download();
  for (const delay of [2000, 8000]) {
    const failed = attempt.state;
    if (!attempt.accepted || failed.errorContext !== "download" ||
        !/\b(?:ERR_HTTP2_PROTOCOL_ERROR|ERR_NETWORK_CHANGED|ERR_CONNECTION_RESET|ERR_CONNECTION_TIMED_OUT|ERR_CONTENT_LENGTH_MISMATCH|ECONNRESET|ETIMEDOUT)\b/u.test(failed.message ?? "")) break;
    await sleep(delay);
    attempt = await download(failed);
  }
}
