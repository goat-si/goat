use super::*;

/// An agent's or MCP client's explicit Followup and Collect stay as asked; an omitted mode keeps
/// steering (as before), Interrupt stays first, and an unknown mode reaches validation unchanged.
#[test]
fn agent_send_mode_keeps_explicit_followup_and_collect() {
    assert_eq!(agent_send_mode(None), Some(InputMode::Steer));
    assert_eq!(
        agent_send_mode(Some(InputMode::Followup)),
        Some(InputMode::Followup)
    );
    assert_eq!(
        agent_send_mode(Some(InputMode::Collect)),
        Some(InputMode::Collect)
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
