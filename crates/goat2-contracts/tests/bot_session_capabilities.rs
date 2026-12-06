use goat2_contracts::bot::BotSessionCapabilities;

fn caps(bits: u8) -> BotSessionCapabilities {
    BotSessionCapabilities {
        personal_memory: bits & 1 != 0,
        history: bits & 2 != 0,
        context_awareness: bits & 4 != 0,
        personal_skills: bits & 8 != 0,
        personal_vaults: bits & 16 != 0,
        chats: bits & 32 != 0,
    }
}

#[test]
fn intersection_is_a_monotonic_meet() {
    for a in 0..64 {
        for b in 0..64 {
            let (a, b) = (caps(a), caps(b));
            let intersection = a.intersect(b);
            assert!(intersection.is_subset_of(a));
            assert!(intersection.is_subset_of(b));
            assert_eq!(intersection, b.intersect(a));
            assert_eq!(a.intersect(a), a);
            assert_eq!(a.is_subset_of(b), intersection == a);
        }
    }
}
