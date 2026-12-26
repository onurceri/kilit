//! Names from `brand.env`. File formats such as `secret://` are not branded:
//! they live in people's projects and must survive a new name.

/// Shown to people.
pub const NAME: &str = env!("BRAND_NAME");
/// The command people and agents type.
pub const COMMAND: &str = env!("BRAND_COMMAND");
/// Internal identifier. It must not change with the name.
pub const ID: &str = env!("BRAND_ID");
/// The Windows named pipe of the service.
pub const PIPE: &str = concat!(r"\\.\pipe\", env!("BRAND_ID"));
/// Everything of an installation on macOS. Only root can change what is in it.
pub const MAC_DIR: &str = concat!("/Library/Application Support/", env!("BRAND_ID"));
