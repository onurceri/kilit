use super::unix::{as_root, is_root, remove_keys, run, warn_about_easy_sudo, warn_about_root, write};
use super::wait_until_ready;
use crate::Result;
use kilit_protocol::brand::{COMMAND, ID, NAME};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

const UNIT: &str = "/etc/systemd/system/secretd.service";
const DAEMON: &str = "/usr/local/libexec/secretd";
const APP: &str = "/usr/local/libexec/kilit-app";
const USER: &str = "secretd";

fn command() -> PathBuf {
    Path::new("/usr/local/bin").join(COMMAND)
}

fn policy() -> PathBuf {
    format!("/usr/share/polkit-1/actions/{ID}.policy").into()
}

fn autostart() -> PathBuf {
    format!("/etc/xdg/autostart/{ID}.desktop").into()
}

pub fn install() -> Result<ExitCode> {
    need_root("install")?;
    if !has("pkcheck") || !has("systemctl") {
        return Err("systemd and polkit are needed; on Debian or Ubuntu: apt install polkitd".into());
    }
    let me = env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
    if run("id", &[USER]).is_err() {
        run("useradd", &["--system", "--no-create-home", "--shell", "/usr/sbin/nologin", USER])?;
    }
    // The installed one can be run again to start the service. The others are not beside it.
    let beside = |name: &str, installed: &str| {
        if me == command() { PathBuf::from(installed) } else { me.with_file_name(name) }
    };
    // Copied, because the user, and so an agent, could replace the original.
    copy(&beside("secretd", DAEMON), Path::new(DAEMON))?;
    copy(&me, &command())?;
    let app = beside("kilit-app", APP);
    if app.exists() {
        copy(&app, Path::new(APP))?;
        write(&autostart(), &format!("[Desktop Entry]\nType=Application\nName={NAME}\nExec={APP}\nNoDisplay=true\n"))?;
    }
    write(
        &policy(),
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE policyconfig PUBLIC "-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN" "http://www.freedesktop.org/standards/PolicyKit/1/policyconfig.dtd">
<policyconfig>
  <vendor>{NAME}</vendor>
  <action id="{ID}.approve">
    <description>Change which programs may use a secret</description>
    <message>{NAME} wants to $(reason)</message>
    <defaults><allow_any>auth_self</allow_any><allow_inactive>auth_self</allow_inactive><allow_active>auth_self</allow_active></defaults>
    <annotate key="org.freedesktop.policykit.owner">unix-user:{USER}</annotate>
  </action>
</policyconfig>
"#
        ),
    )?;
    write(
        Path::new(UNIT),
        &format!(
            "[Unit]
Description={NAME}
After=network.target polkit.service

[Service]
ExecStart={DAEMON}
User={USER}
StateDirectory=secretd
StateDirectoryMode=0700
RuntimeDirectory=secretd
Restart=on-failure
LimitCORE=0
CapabilityBoundingSet=
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateDevices=yes
PrivateTmp=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes

[Install]
WantedBy=multi-user.target
"
        ),
    )?;
    run("systemctl", &["daemon-reload"])?;
    run("systemctl", &["enable", "secretd"])?;
    // Otherwise systemd refuses to start it again right after it failed a few times.
    let _ = run("systemctl", &["reset-failed", "secretd"]);
    run("systemctl", &["restart", "secretd"])?;
    warn_about_easy_root();
    wait_until_ready()?;
    Ok(ExitCode::SUCCESS)
}

pub const KEPT: &str = "Saved keys stay in /var/lib/secretd, and are there again after a new installation.";
const KEYS: &str = "/var/lib/secretd";

pub fn remove_everything(erase: bool) -> Result<()> {
    as_root(&["service", "uninstall", if erase { "--delete-keys" } else { "--keep-keys" }])?;
    // The window of this user, which started at login.
    let running = fs::read_dir("/proc").into_iter().flatten().flatten().filter(|p| {
        // Linux adds " (deleted)" once the file is gone.
        fs::read_link(p.path().join("exe")).is_ok_and(|exe| exe.to_string_lossy().starts_with(APP))
    });
    for process in running {
        let _ = run("sh", &["-c", &format!("kill {}", process.file_name().to_string_lossy())]);
    }
    Ok(())
}

pub fn uninstall(erase: bool) -> Result<ExitCode> {
    need_root("uninstall")?;
    let _ = run("systemctl", &["disable", "--now", "secretd"]);
    for file in [Path::new(UNIT), &policy(), &autostart(), Path::new(DAEMON), Path::new(APP), &command()] {
        if fs::remove_file(file).is_ok() {
            println!("Removed {}", file.display());
        }
    }
    run("systemctl", &["daemon-reload"])?;
    if erase {
        // The user stays with its files, because another one could get its number.
        remove_keys(KEYS)?;
        let _ = run("userdel", &[USER]);
    }
    Ok(ExitCode::SUCCESS)
}

fn need_root(action: &str) -> Result<()> {
    if is_root()? {
        return Ok(());
    }
    Err(format!("this sets up a system service; run: sudo {COMMAND} service {action}"))
}

/// Other ways to become root without a password.
fn warn_about_easy_root() {
    warn_about_easy_sudo();
    let Ok(user) = env::var("SUDO_USER") else { return };
    if run("id", &["-nG", &user]).is_ok_and(|groups| groups.split_whitespace().any(|g| g == "docker")) {
        warn_about_root(&user, "the docker group, which can become root");
    }
    if fs::read_to_string("/proc/version").is_ok_and(|v| v.to_lowercase().contains("microsoft")) {
        warn_about_root(&user, "WSL, where `wsl -u root` needs no password");
    }
}

fn has(program: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|dir| dir.join(program).exists())
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let problem = |e| format!("{}: {e}", from.display());
    fs::create_dir_all(to.parent().unwrap()).map_err(problem)?;
    // A running program cannot be written to, but it can be replaced. What is installed stays
    // until the new one is complete.
    let new = to.with_extension("new");
    fs::copy(from, &new).map_err(problem)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).map_err(problem)?;
    fs::rename(&new, to).map_err(problem)
}
