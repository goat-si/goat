//! The code of a GOAT app: read from a repository archive ([archive]) or a folder ([folder]) and shown as one page
//! ([document]).

pub mod archive;
mod collect;
pub mod document;
mod folder;

pub use archive::{pack, unpack, unpack_release};
pub use collect::{Unpacked, is_without_page};
pub use document::{AppPage, app_page, check_page};
pub use folder::{read_folder, write_folder};
