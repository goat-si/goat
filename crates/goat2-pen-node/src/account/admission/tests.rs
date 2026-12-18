//! Tests of the admission part (unit tests: the part's API is the crate's). Every home is a fresh temporary folder;
//! nothing here starts a host or reads a live data home.

mod books;
mod cross_joiner;
mod decisions;
mod fixture;
mod go_interop;
mod go_oracle;
mod protocol;
