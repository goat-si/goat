//! The image readiness port is installed for real engines and left out for fake ones, which must not
//! run this machine's image CLIs.

use super::image_tools_port;

#[test]
fn only_a_real_engine_gets_the_image_readiness_port() {
    assert!(image_tools_port(true).is_some());
    assert!(image_tools_port(false).is_none());
}
