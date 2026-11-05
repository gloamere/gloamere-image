//! Shell integration for gloamere-image.
//!
//! [`assoc`] decides which extensions should open with us, as a diff against the
//! registry state. The Win32 writer that applies that plan, and the COM thumbnail
//! provider, are the next step; keeping the planner free of Win32 is what makes it
//! testable without a registry.

pub mod assoc;
pub mod selection;

#[cfg(windows)]
pub mod dll;
#[cfg(windows)]
pub mod registry;
#[cfg(windows)]
pub mod thumb;
