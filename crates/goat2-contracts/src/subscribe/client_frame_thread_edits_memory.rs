//! ClientFrame variants, part 8 of 10: delegates to client_frame_thread_edits! -> client_frame_memory!.

macro_rules! client_frame_thread_edits_memory {
    ($($variants:tt)*) => {
        client_frame_thread_edits! {
            $($variants)*
        }
    };
}
