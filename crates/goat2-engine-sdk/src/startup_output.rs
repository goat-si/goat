use super::{ChildStdout, Duration, ExitSummary, io};

/// Observe the first read, before JSONL framing. Even a malformed or partial reply
/// rules out a silent startup failure. A failed write can race the reader, so wait
/// for its verdict after reaping the process instead of sampling a flag.
pub(crate) struct StartupOutput {
    stdout: ChildStdout,
    first: Option<tokio::sync::oneshot::Sender<bool>>,
}

impl StartupOutput {
    pub(crate) fn observe(stdout: ChildStdout) -> (Self, tokio::sync::oneshot::Receiver<bool>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        (
            Self {
                stdout,
                first: Some(tx),
            },
            rx,
        )
    }
}

impl tokio::io::AsyncRead for StartupOutput {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = std::pin::Pin::new(&mut self.stdout).poll_read(cx, buf);
        if result.is_ready()
            && buf.capacity() > before
            && let Some(tx) = self.first.take()
        {
            let _ = tx.send(
                matches!(result, std::task::Poll::Ready(Ok(()))) && buf.filled().len() == before,
            );
        }
        result
    }
}

impl ExitSummary {
    pub(crate) async fn failed_before_output(
        &self,
        empty: tokio::sync::oneshot::Receiver<bool>,
    ) -> bool {
        !self.signalled
            && self.status.is_some_and(|status| !status.success())
            && matches!(
                tokio::time::timeout(Duration::from_millis(500), empty).await,
                Ok(Ok(true))
            )
    }
}
