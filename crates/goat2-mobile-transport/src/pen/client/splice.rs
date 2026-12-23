//! Bridges an encrypted `NoiseSession` and its Pen stream to an `AsyncRead + AsyncWrite` duplex stream.

use crate::pen::noise::NoiseSession;
use crate::pen::stream::{MAX_STREAM_DATA, PenStreamState, StreamRecord};
use crate::pen::wire::close_code;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};

use super::{CLOSE_HANDSHAKE_TIMEOUT, OuterLink, OuterWrite};

// ---- Bridge encrypted NoiseSession + Pen Stream -> AsyncRead/AsyncWrite DuplexStream ----

/// The consumer owns the splice lifetime even when the sender is stuck waiting
/// for flow credit and cannot detect EOF by reading the duplex stream.
pub struct PenIo {
    io: DuplexStream,
    _owner: oneshot::Sender<()>,
}

impl AsyncRead for PenIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl AsyncWrite for PenIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// Splice a confirmed `NoiseSession` over `OuterLink` into a bidirectional `DuplexStream` speaking
/// Pen's `DATA`/`FIN`/`CREDIT` inner stream protocol.
pub fn splice_pen_stream(
    mut link: OuterLink,
    session: NoiseSession,
) -> (PenIo, oneshot::Receiver<Option<u16>>) {
    let (owner, abandoned) = oneshot::channel();
    let (client_io, mut bridge_io) = tokio::io::duplex(256 * 1024);
    let (close_code_tx, close_code_rx) = oneshot::channel::<Option<u16>>();

    tokio::spawn(async move {
        let (mut bridge_rd, mut bridge_wr) = tokio::io::split(&mut bridge_io);
        let state = Arc::new(Mutex::new(PenStreamState::default()));
        let window_notify = Arc::new(Notify::new());
        let (send_rec_tx, mut send_rec_rx) = mpsc::channel::<Vec<u8>>(128);
        // Coalesced, non-blocking outbound CREDIT path so `reader_task` never deadlocks behind
        // stalled outbound DATA and peer flow-control credits jump ahead of queued DATA records.
        let pending_credit = Arc::new(AtomicUsize::new(0));
        let credit_notify = Arc::new(Notify::new());
        let mut send_cipher = session.send;
        let mut recv_cipher = session.recv;

        // Task 1: encrypt & write outbound stream records onto OuterLink (prioritizing CREDIT).
        let link_tx = link.tx.clone();
        let link_writer_code = Arc::clone(&link.writer_close_code);
        let pending_credit_enc = Arc::clone(&pending_credit);
        let credit_notify_enc = Arc::clone(&credit_notify);
        let encrypt_task = async move {
            let take_credit_ciphertext = |pending: &AtomicUsize,
                                          cipher: &mut crate::pen::noise::CipherState|
             -> Result<Option<Vec<u8>>, u16> {
                let n = pending.swap(0, Ordering::AcqRel);
                if n == 0 {
                    return Ok(None);
                }
                let credit = u32::try_from(n).unwrap_or(u32::MAX);
                if n > credit as usize {
                    pending.fetch_add(n - credit as usize, Ordering::AcqRel);
                }
                let pt = StreamRecord::Credit(credit)
                    .encode()
                    .map_err(|e| e.close_code())?;
                let ct = cipher.encrypt_record(&pt).map_err(|_| close_code::CRYPTO)?;
                Ok(Some(ct))
            };
            let closed_code = |slot: &AtomicU16| {
                let c = slot.load(Ordering::Acquire);
                if c != 0 { c } else { close_code::ABNORMAL }
            };

            loop {
                while let Some(ct) =
                    match take_credit_ciphertext(&pending_credit_enc, &mut send_cipher) {
                        Ok(v) => v,
                        Err(code) => return Some(code),
                    }
                {
                    if link_tx
                        .send(OuterWrite::Binary {
                            data: ct,
                            ack: None,
                            gate: None,
                        })
                        .await
                        .is_err()
                    {
                        return Some(closed_code(&link_writer_code));
                    }
                }

                let notified = credit_notify_enc.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if pending_credit_enc.load(Ordering::Acquire) > 0 {
                    continue;
                }

                let pt = tokio::select! {
                    biased;
                    () = &mut notified => continue,
                    rec = send_rec_rx.recv() => match rec {
                        Some(pt) => pt,
                        None => break,
                    },
                };

                let ct = match send_cipher.encrypt_record(&pt) {
                    Ok(ct) => ct,
                    Err(_) => return Some(close_code::CRYPTO),
                };
                if link_tx
                    .send(OuterWrite::Binary {
                        data: ct,
                        ack: None,
                        gate: None,
                    })
                    .await
                    .is_err()
                {
                    return Some(closed_code(&link_writer_code));
                }
            }

            while let Some(ct) = match take_credit_ciphertext(&pending_credit_enc, &mut send_cipher)
            {
                Ok(v) => v,
                Err(code) => return Some(code),
            } {
                if link_tx
                    .send(OuterWrite::Binary {
                        data: ct,
                        ack: None,
                        gate: None,
                    })
                    .await
                    .is_err()
                {
                    return Some(closed_code(&link_writer_code));
                }
            }
            None
        };

        // Task 2: read from inner WebSocket (`bridge_rd`), chunk into <= 65518B DATA respecting 512 KiB window.
        let st_send = Arc::clone(&state);
        let wn_send = Arc::clone(&window_notify);
        let rec_tx_send = send_rec_tx.clone();
        let sender_task = async move {
            let mut buf = vec![0u8; MAX_STREAM_DATA];
            loop {
                let n = match bridge_rd.read(&mut buf).await {
                    Ok(0) => {
                        let _ = st_send.lock().await.on_send_fin();
                        if let Ok(rec) = StreamRecord::Fin.encode() {
                            let _ = rec_tx_send.send(rec).await;
                        }
                        return None;
                    }
                    Ok(n) => n,
                    Err(_) => return Some(close_code::OFFLINE),
                };
                let mut offset = 0usize;
                while offset < n {
                    let take = loop {
                        let avail = st_send.lock().await.available_send_window();
                        if avail > 0 {
                            let chunk_len = (n - offset).min(avail).min(MAX_STREAM_DATA);
                            if let Err(e) = st_send.lock().await.on_send_data(chunk_len) {
                                return Some(e.close_code());
                            }
                            break chunk_len;
                        }
                        wn_send.notified().await;
                    };
                    let rec = match StreamRecord::Data(buf[offset..offset + take].to_vec()).encode()
                    {
                        Ok(r) => r,
                        Err(e) => return Some(e.close_code()),
                    };
                    if rec_tx_send.send(rec).await.is_err() {
                        return Some(close_code::ABNORMAL);
                    }
                    offset += take;
                }
            }
        };

        // Task 3: read ciphertext from OuterLink, decrypt, apply PenStreamState, write to `bridge_wr`, send CREDITs.
        let st_recv = Arc::clone(&state);
        let wn_recv = Arc::clone(&window_notify);
        let pending_credit_recv = Arc::clone(&pending_credit);
        let credit_notify_recv = Arc::clone(&credit_notify);
        let link_reader = &mut link;
        let reader_task = async move {
            loop {
                let ct = match link_reader.recv_binary().await {
                    Ok(ct) => ct,
                    Err(e) => return e.close_code(),
                };
                let pt = match recv_cipher.decrypt_record(&ct) {
                    Ok(pt) => pt,
                    Err(_) => {
                        return Some(close_code::CRYPTO);
                    }
                };
                let outcome = match st_recv.lock().await.on_recv_record(&pt) {
                    Ok(o) => o,
                    Err(e) => {
                        let c = e.close_code();

                        return Some(c);
                    }
                };
                wn_recv.notify_one();
                if let Some(data) = outcome.data {
                    let len = data.len();
                    if bridge_wr.write_all(&data).await.is_err() {
                        return Some(close_code::NORMAL);
                    }
                    if let Some(credit) = st_recv.lock().await.on_consumed(len) {
                        pending_credit_recv.fetch_add(credit as usize, Ordering::AcqRel);
                        credit_notify_recv.notify_one();
                    }
                }
                if let Some(final_credit) = outcome.credit_to_send {
                    pending_credit_recv.fetch_add(final_credit as usize, Ordering::AcqRel);
                    credit_notify_recv.notify_one();
                }
                if outcome.peer_fin {
                    let _ = bridge_wr.shutdown().await;
                    if outcome.clean_close {
                        return Some(close_code::NORMAL);
                    }
                }
            }
        };

        let code = {
            let pump = async move {
                let code = tokio::select! {
                    c = reader_task => c,
                    c = sender_task => c,
                };
                drop(send_rec_tx);
                code
            };
            tokio::pin!(pump, encrypt_task);
            // Drain FIN and any already accepted inner close before closing the outer
            // writer. Never wait indefinitely for the peer to return stream credit.
            let run = async {
                tokio::select! {
                    c = &mut pump => {
                        if c.is_none() || c == Some(close_code::NORMAL) {
                            let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, &mut encrypt_task).await;
                        }
                        c
                    },
                    c = &mut encrypt_task => c,
                }
            };
            tokio::pin!(run);
            tokio::select! {
                c = &mut run => c,
                _ = abandoned => tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, &mut run)
                    .await.unwrap_or(Some(close_code::NORMAL)),
            }
        };
        link.close(code.unwrap_or(close_code::NORMAL)).await;
        let _ = close_code_tx.send(code);
    });

    (
        PenIo {
            io: client_io,
            _owner: owner,
        },
        close_code_rx,
    )
}
