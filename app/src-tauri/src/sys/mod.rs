//! Everything the app asks of the operating system, written once for each one.
//!
//! The rest of the app holds the rules; these files hold the calls. Both files offer the same
//! functions, so a module that uses `sys::` builds on Windows and on macOS.

mod login_file;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FieldIdentity {
    Native { spot: crate::deliver::Spot, thread: u32 },
    Accessibility { process: u32, runtime: Vec<i32> },
    #[cfg(target_os = "macos")]
    Ax { process: u32, element: std::sync::Arc<mac::FieldElement> },
}

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;
