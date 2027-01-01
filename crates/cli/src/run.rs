use crate::{Result, envfile, project_root};
use kilit_protocol::{Ask, GrantedItem, Request, Response};
use std::fs;
use std::process::{Child, Command, ExitCode};

pub fn run(files: &[&str], command: &[&str]) -> Result<ExitCode> {
    let refs = envfile::refs(files)?;
    let mut missing = Default::default();
    if !refs.is_empty() {
        let items = match kilit_client::call(&Request::List { project: project_root()? })? {
            Response::Granted { items } => items,
            other => return Err(kilit_client::unexpected(other)),
        };
        let asks = |i: &GrantedItem| i.rules.ask == Ask::EveryRun && refs.values().any(|r| r.name == i.name);
        for item in items.iter().filter(|i| asks(i)) {
            eprintln!("Waiting for the human, who allows every run that uses {}.", item.name);
        }
        missing = envfile::missing(&refs, &items, !files.is_empty());
    }
    let refs = refs.into_iter().map(|(variable, r)| (variable, r.name)).collect();
    // `_session` must stay open: closing it ends the proxy session.
    let (response, _session) = kilit_client::open(&Request::Session { project: project_root()?, refs })?;
    let Response::Session { proxy, ca_pem, env } = response else {
        // The service records the blocked run, but does not know the files, so the command
        // that fits them is put together here.
        let message = kilit_client::unexpected(response);
        let better = missing.iter().find_map(|(name, command)| {
            let start = format!("this project has no access to {name:?};");
            message.starts_with(&start).then(|| format!("{start} run: {command} --host HOST"))
        });
        return Err(better.unwrap_or(message));
    };

    let dir = tempfile::Builder::new().prefix("kilit-run-").tempdir().map_err(|e| e.to_string())?;
    let (ca, bundle) = (dir.path().join("ca.pem"), dir.path().join("bundle.pem"));
    let roots = system::certificates().ok_or("no system certificates found")?;
    fs::write(&ca, &ca_pem)
        .and_then(|_| fs::write(&bundle, format!("{roots}\n{ca_pem}")))
        .map_err(|e| e.to_string())?;

    let mut child = system::program(command[0]);
    child
        .args(&command[1..])
        .envs(env)
        .envs([("HTTPS_PROXY", &proxy), ("https_proxy", &proxy)])
        .envs([("NO_PROXY", "localhost,127.0.0.1,::1"), ("no_proxy", "localhost,127.0.0.1,::1")])
        .env("NODE_USE_ENV_PROXY", "1")
        .env("NODE_EXTRA_CA_CERTS", &ca)
        .envs([("SSL_CERT_FILE", &bundle), ("REQUESTS_CA_BUNDLE", &bundle), ("CURL_CA_BUNDLE", &bundle)]);
    let start = |c: &mut Command| c.spawn().map_err(|e| format!("{}: {e}", command[0]));
    Ok(ExitCode::from(system::supervise(|| start(&mut child))?))
}

#[cfg(unix)]
mod system {
    use super::*;
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    use std::os::unix::process::ExitStatusExt;

    pub fn certificates() -> Option<String> {
        ["/etc/ssl/cert.pem", "/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt"]
            .iter()
            .find_map(|p| fs::read_to_string(p).ok())
    }

    pub fn program(name: &str) -> Command {
        Command::new(name)
    }

    /// Passes signals on, so that the caller can clean up after the child.
    pub fn supervise(start: impl FnOnce() -> Result<Child>) -> Result<u8> {
        // Registered before the child starts, so that no signal can skip the cleanup.
        let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(|e| e.to_string())?;
        let mut child = start()?;
        let pid = child.id().to_string();
        let handle = signals.handle();
        let forward = std::thread::spawn(move || {
            for signal in signals.forever() {
                // The terminal already delivers Ctrl+C to the child.
                if signal != SIGINT {
                    let _ = Command::new("/bin/kill").args([format!("-{signal}"), pid.clone()]).status();
                }
            }
        });
        let status = child.wait().map_err(|e| e.to_string())?;
        handle.close();
        let _ = forward.join();
        Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)) as u8)
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use base64::prelude::*;
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    pub fn certificates() -> Option<String> {
        let pem = |der: &[u8]| {
            let text = BASE64_STANDARD.encode(der);
            let lines: Vec<_> = text.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap()).collect();
            format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
        };
        let certs = rustls_native_certs::load_native_certs().certs;
        (!certs.is_empty()).then(|| certs.iter().map(|c| pem(c)).collect())
    }

    /// Finds `npm.cmd` for `npm`, which Windows itself only does for `.exe`.
    pub fn program(name: &str) -> Command {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let found = std::env::split_paths(&path)
            .flat_map(|dir| ["exe", "cmd", "bat"].map(|end| dir.join(format!("{name}.{end}"))))
            .find(|file| file.is_file());
        found.map_or_else(|| Command::new(name), Command::new)
    }

    /// Ctrl+C reaches the child too. We only have to outlive it to clean up.
    pub fn supervise(start: impl FnOnce() -> Result<Child>) -> Result<u8> {
        unsafe extern "system" fn ignore(_: u32) -> i32 {
            1
        }
        // SAFETY: the handler lives as long as the program and touches nothing.
        unsafe { SetConsoleCtrlHandler(Some(ignore), 1) };
        let status = start()?.wait().map_err(|e| e.to_string())?;
        Ok(status.code().map_or(1, |c| u8::try_from(c).unwrap_or(1)))
    }
}
