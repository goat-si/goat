use super::*;

#[test]
fn agent_send_mode_steers_non_interrupt_and_preserves_unknown() {
    assert_eq!(agent_send_mode(None), Some(InputMode::Steer));
    assert_eq!(
        agent_send_mode(Some(InputMode::Followup)),
        Some(InputMode::Steer)
    );
    assert_eq!(
        agent_send_mode(Some(InputMode::Collect)),
        Some(InputMode::Steer)
    );
    assert_eq!(
        agent_send_mode(Some(InputMode::Steer)),
        Some(InputMode::Steer)
    );
    assert_eq!(
        agent_send_mode(Some(InputMode::Interrupt)),
        Some(InputMode::Interrupt)
    );
    assert_eq!(
        agent_send_mode(Some(InputMode::Unknown("queue".into()))),
        Some(InputMode::Unknown("queue".into()))
    );
}
