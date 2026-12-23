//! Prints how long one step of a moving face takes: the clock, the outlines, and packing them for the FFI. The limit is
//! 0.3 ms (p95) on a phone, which adds the FFI's own copy into Swift or Kotlin.
//!
//!     cargo run --release -p goat2-bot-face --example frame_time
//!
//! With the profile the phone library ships in:
//!
//!     cargo run --profile release-mobile -p goat2-bot-face --example frame_time

use std::hint::black_box;
use std::time::Instant;

use goat2_bot_face::{FaceEngine, FaceMove, FaceState, rest_frame};

const FRAMES: usize = 60 * 60;

fn micros(work: impl FnOnce()) -> f64 {
    let start = Instant::now();
    work();
    start.elapsed().as_secs_f64() * 1e6
}

fn main() {
    let first = micros(|| {
        black_box(FaceEngine::new("goat", "first", 96.0, FaceState::Idle));
    });
    println!("microseconds");
    println!("first engine, with reading the rig: {first:.0}");

    println!(
        "a step while the face moves, one minute at 60 frames per second with a full turn every 2 s:"
    );
    for shape in ["goat", "star"] {
        let mut face = FaceEngine::new(shape, "frame-time", 96.0, FaceState::Working);
        let mut times = Vec::with_capacity(FRAMES);
        for frame in 0..FRAMES {
            if frame % 120 == 0 {
                face.play(if frame % 240 == 0 {
                    FaceMove::Spin
                } else {
                    FaceMove::Flip
                });
            }
            let mut drawn = false;
            let time = micros(|| {
                let packed = face.step(1000.0 / 60.0).map(|frame| frame.pack());
                drawn = black_box(packed).is_some();
            });
            if drawn {
                times.push(time);
            }
        }
        times.sort_by(f64::total_cmp);
        let at = |share: usize| times[(times.len() - 1) * share / 100];
        println!(
            "  {shape}: p50 {:.1}, p95 {:.1}, p99 {:.1}, max {:.1} over {} frames",
            at(50),
            at(95),
            at(99),
            at(100),
            times.len()
        );
    }

    let still = micros(|| {
        for _ in 0..100 {
            black_box(rest_frame("goat", FaceState::Sleeping).pack());
        }
    });
    println!("one still picture: {:.1}", still / 100.0);
}
