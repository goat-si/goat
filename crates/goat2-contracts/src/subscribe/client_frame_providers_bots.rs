//! ClientFrame variants, part 3 of 10: delegates to client_frame_bots_mcp! -> client_frame_providers!.

macro_rules! client_frame_providers_bots {
    ($($variants:tt)*) => {
        client_frame_bots_mcp! {
            $($variants)*
        }
    };
}
