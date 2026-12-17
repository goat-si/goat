//! Usage output copied from the Go command; Dev follows devsrc.sh.
use crate::channel::Channel;
pub const RELEASE: &str = include_str!("usage.txt");
pub fn usage(channel: Channel) -> String {
    match channel {
        Channel::Release => RELEASE.to_owned(),
        Channel::Dev => RELEASE
            .replace("goat2-pen ", "goat2-dev-pen ")
            .replace("goat2-pen-<", "goat2-dev-pen-<")
            .replace("goat2-pen-*", "goat2-dev-pen-*")
            .replace(".local/bin/goat2-pen", ".local/bin/goat2-dev-pen"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dev_usage_matches_literal() {
        assert_eq!(
            super::usage(crate::channel::Channel::Dev),
            include_str!("usage-dev.txt")
        );
    }
}
