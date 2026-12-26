//! The background service. It holds the secrets and never gives one to a client.

fn main() -> std::io::Result<()> {
    kilit_platform::run()
}
