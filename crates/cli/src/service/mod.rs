//! Installs the background service with the system's own service manager.

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod system;
#[cfg(unix)]
mod unix;

#[cfg(windows)]
pub use system::check_uninstall;
#[cfg(unix)]
pub use system::uninstall;
pub use system::{KEPT, install, remove_everything};
#[cfg(unix)]
pub use unix::check_uninstall;

use crate::Result;
use kilit_protocol::Request;
use kilit_protocol::brand::NAME;
use std::thread::sleep;
use std::time::Duration;

/// Service managers report success before the service accepts connections.
fn wait_until_ready() -> Result<()> {
    for _ in 0..100 {
        if kilit_client::call(&Request::Overview).is_ok() {
            println!("{NAME} is running and will start with the computer.");
            println!("{}", crate::history::about());
            return Ok(());
        }
        sleep(Duration::from_millis(100));
    }
    Err(format!("{NAME} was started but does not answer"))
}
