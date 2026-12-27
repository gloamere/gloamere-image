//! Shell integration for gloamere-image.
//!
//! [`assoc`] decides which extensions should open with us, as a diff against the
//! registry state. The Win32 writer applies that plan. Explorer loads the COM
//! provider and delegates thumbnail decoding to a bounded child process.

pub mod assoc;
pub mod selection;

#[cfg(windows)]
pub mod dll;
#[cfg(windows)]
pub mod registry;
#[cfg(windows)]
pub mod thumb;
