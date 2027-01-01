use super::unix::{as_root, is_root, remove_keys, run, warn_about_easy_sudo, write};
use super::wait_until_ready;
use crate::Result;
use kilit_protocol::brand::{COMMAND, ID, MAC_DIR, NAME};
use std::io::{IsTerminal, stdin};
use std::os::unix::fs::{PermissionsExt, chown, symlink};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

const USER: &str = "_secretd";
/// Apple's accounts for services have lower numbers, and people's start at 501.
const NUMBERS: std::ops::RangeInclusive<u32> = 320..=390;
/// Suffix of the label, and whether launchd restarts it. The window stays closed when the
/// human quits it.
const AGENTS: [(&str, bool); 2] = [("approver", true), ("app", false)];

fn label(suffix: &str) -> String {
    format!("{ID}.{suffix}")
}

fn app() -> PathBuf {
    Path::new(MAC_DIR).join(format!("{NAME}.app"))
}

/// In a bundle of its own, because Touch ID shows the name and icon of the program that asks.
fn approver(app: &Path) -> PathBuf {
    app.join(format!("Contents/Helpers/{NAME}.app"))
}

/// What launchd starts. macOS shows people the names of these files when they run in the
/// background. The Makefile gives them the same names.
fn program(suffix: &str) -> PathBuf {
    let (bundle, file) = match suffix {
        "approver" => (approver(&app()), "Touch ID"),
        "app" => (app(), "App"),
        _ => (app(), "Service"),
    };
    bundle.join(format!("Contents/MacOS/{NAME} {file}"))
}

fn daemon() -> PathBuf {
    format!("/Library/LaunchDaemons/{}.plist", label("secretd")).into()
}

fn agent(suffix: &str) -> PathBuf {
    format!("/Library/LaunchAgents/{}.plist", label(suffix)).into()
}

/// The command, and the app where people look for it.
fn links() -> [(PathBuf, PathBuf); 2] {
    [
        (Path::new("/usr/local/bin").join(COMMAND), app().join("Contents/MacOS/kilit")),
        (format!("/Applications/{NAME}.app").into(), app()),
    ]
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| format!("{} is not valid UTF-8", path.display()))
}

fn launchctl(args: &[&str]) -> Result<String> {
    run("/bin/launchctl", args)
}

pub fn install() -> Result<ExitCode> {
    let me = env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
    let source = me.ancestors().find(|p| approver(p).exists());
    let source = source.ok_or("this program is not in its app; build and install it with: make install")?;
    if !is_root()? {
        let old = env::home_dir().unwrap_or_default().join(format!("Library/LaunchAgents/{}.plist", label("secretd")));
        if old.exists() {
            return Err(format!("remove the older {NAME} in your home folder first, with: {COMMAND} uninstall"));
        }
        explain("Installing")?;
        as_root(&["service", "install"])?;
        return Ok(ExitCode::SUCCESS);
    }

    let account = account()?;
    stop();
    folder(Path::new(MAC_DIR), 0, 0o755)?;
    if source != app() {
        copy(source)?;
    }
    let keys = Path::new(MAC_DIR).join("keys");
    folder(&keys, account, 0o700)?;
    folder(&Path::new(MAC_DIR).join("run"), account, 0o755)?;
    // The mark stays on the folder. Backups would be copies that no longer need this Mac.
    if run("/usr/bin/tmutil", &["addexclusion", text(&keys)?]).is_err() {
        eprintln!("Warning: Time Machine may copy the saved keys. Exclude this folder: {}", keys.display());
    }

    let requirement = requirement(&approver(&app()))?;
    write(&daemon(), &daemon_plist(text(&program("secretd"))?, &requirement))?;
    for (suffix, keep_alive) in AGENTS {
        write(&agent(suffix), &agent_plist(&label(suffix), text(&program(suffix))?, keep_alive))?;
    }
    for (link, target) in links() {
        unlink(&link);
        fs::create_dir_all(link.parent().unwrap()).map_err(|e| e.to_string())?;
        if let Err(e) = symlink(target, &link) {
            eprintln!("Warning: cannot make {}: {e}", link.display());
        }
    }
    start("system", &daemon())?;
    if let Some(session) = session() {
        for (suffix, ..) in AGENTS {
            // Over SSH there is no session with a screen. They start with the next login.
            if let Err(e) = start(&session, &agent(suffix)) {
                eprintln!("Warning: log out and in again to finish. {e}");
            }
        }
    }
    if run("/usr/bin/fdesetup", &["status"]).is_ok_and(|status| status.contains("FileVault is Off")) {
        eprintln!("Warning: FileVault is off, so whoever has this Mac can change its programs, {NAME}'s too.");
        eprintln!("Turn it on in System Settings > Privacy & Security.");
    }
    warn_about_easy_sudo();
    wait_until_ready()?;
    Ok(ExitCode::SUCCESS)
}

/// Appears right before the system asks for the password.
fn explain(action: &str) -> Result<()> {
    if !stdin().is_terminal() {
        return Err("this needs an administrator's password, so run it in your own terminal".into());
    }
    println!(
        "{action} {NAME} needs an administrator's password. Its programs and your saved keys are
kept where only the system can change them, so that an agent on this Mac cannot swap
{NAME} for a fake. macOS asks for the password; {NAME} does not see it.
"
    );
    Ok(())
}

/// The session of the human who runs the installer.
fn session() -> Option<String> {
    env::var("SUDO_UID").ok().filter(|uid| uid != "0").map(|uid| format!("gui/{uid}"))
}

/// The number of the service's own account, which is made if needed.
fn account() -> Result<u32> {
    if let Ok(id) = run("/usr/bin/id", &["-u", USER]) {
        return id.trim().parse().map_err(|_| format!("{USER} has no number"));
    }
    let list = |kind: &str, field: &str| run("/usr/bin/dscl", &[".", "-list", kind, field]);
    let taken = list("/Users", "UniqueID")? + &list("/Groups", "PrimaryGroupID")?;
    let id = free(&taken).ok_or("no number is free for a new system account")?;
    let number = id.to_string();
    let create = |path: &str, field: &str, value: &str| run("/usr/bin/dscl", &[".", "-create", path, field, value]);
    let (group, user) = (format!("/Groups/{USER}"), format!("/Users/{USER}"));
    create(&group, "PrimaryGroupID", &number)?;
    create(&group, "RealName", NAME)?;
    create(&user, "RealName", NAME)?;
    create(&user, "PrimaryGroupID", &number)?;
    create(&user, "UserShell", "/usr/bin/false")?;
    create(&user, "NFSHomeDirectory", "/var/empty")?;
    create(&user, "Password", "*")?;
    create(&user, "IsHidden", "1")?;
    // Last, because the account counts as made once it has a number.
    create(&user, "UniqueID", &number)?;
    Ok(id)
}

/// The highest number that no user and no group has, in `dscl`'s lists.
fn free(taken: &str) -> Option<u32> {
    let taken: Vec<u32> = taken.lines().filter_map(|l| l.split_whitespace().last()?.parse().ok()).collect();
    NUMBERS.rev().find(|n| !taken.contains(n))
}

fn folder(path: &Path, owner: u32, mode: u32) -> Result<()> {
    let problem = |e| format!("{}: {e}", path.display());
    fs::create_dir_all(path).map_err(problem)?;
    // User and group have the same number.
    chown(path, Some(owner), Some(owner)).map_err(problem)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(problem)
}

/// Copied, because the user, and so an agent, could replace the original.
fn copy(source: &Path) -> Result<()> {
    let new = Path::new(MAC_DIR).join("new.app");
    let path = text(&new)?;
    let _ = fs::remove_dir_all(&new);
    run("/bin/cp", &["-R", text(source)?, path])?;
    run("/usr/sbin/chown", &["-R", "root:wheel", path])?;
    run("/bin/chmod", &["-R", "u=rwX,go=rX", path])?;
    // Before anything of it runs or is trusted.
    run("/usr/bin/codesign", &["--verify", "--deep", "--strict", path])?;
    let _ = fs::remove_dir_all(app());
    fs::rename(&new, app()).map_err(|e| format!("{}: {e}", app().display()))
}

/// What only this build of a program meets.
fn requirement(program: &Path) -> Result<String> {
    let out = run("/usr/bin/codesign", &["-d", "-r-", text(program)?])?;
    let found = out.lines().find_map(|l| l.split_once("designated => ")).map(|(_, r)| r.trim().to_owned());
    found.ok_or_else(|| format!("{} is not signed", program.display()))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn plist(label: &str, arguments: &[&str], more: &str) -> String {
    let arguments: String = arguments.iter().map(|a| format!("<string>{}</string>", escape(a))).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array>{arguments}</array>
<key>RunAtLoad</key><true/>
<key>ProcessType</key><string>Interactive</string>
{more}
</dict></plist>
"#
    )
}

fn daemon_plist(program: &str, approver: &str) -> String {
    let more = format!(
        "<key>KeepAlive</key><true/>
<key>UserName</key><string>{USER}</string>
<key>GroupName</key><string>{USER}</string>
<key>MachServices</key><dict><key>{ID}.approval</key><true/></dict>
<key>HardResourceLimits</key><dict><key>Core</key><integer>0</integer></dict>"
    );
    plist(&label("secretd"), &[program, approver], &more)
}

fn agent_plist(label: &str, program: &str, keep_alive: bool) -> String {
    let more = format!(
        "<key>KeepAlive</key><{keep_alive}/>
<key>LimitLoadToSessionType</key><string>Aqua</string>"
    );
    plist(label, &[program], &more)
}

fn start(domain: &str, file: &Path) -> Result<()> {
    let mut problem = String::new();
    // The old process may need a moment to go.
    for _ in 0..20 {
        match launchctl(&["bootstrap", domain, text(file)?]) {
            Ok(_) => return Ok(()),
            Err(e) => problem = e,
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err(format!("{}: {problem}", file.display()))
}

fn stop() {
    if let Some(session) = session() {
        for (suffix, ..) in AGENTS {
            let _ = launchctl(&["bootout", &format!("{session}/{}", label(suffix))]);
        }
        // The human can also have opened the app from Finder or from a build folder. launchd does
        // not know that one, which would stay beside the new one with the old code.
        let user = session.trim_start_matches("gui/");
        let _ = run("/usr/bin/pkill", &["-x", "-U", user, &format!("{NAME} App")]);
    }
    let _ = launchctl(&["bootout", &format!("system/{}", label("secretd"))]);
}

/// Only if it is a link: something else with this name is not ours.
fn unlink(link: &Path) -> bool {
    link.is_symlink() && fs::remove_file(link).is_ok()
}

pub const KEPT: &str = "Saved keys stay on this Mac, and are there again after a new installation.";

pub fn remove_everything(erase: bool) -> Result<()> {
    if !is_root()? {
        explain("Removing")?;
    }
    as_root(&["service", "uninstall", if erase { "--delete-keys" } else { "--keep-keys" }])
}

pub fn uninstall(erase: bool) -> Result<ExitCode> {
    if !is_root()? {
        return Err(format!("run: {COMMAND} uninstall"));
    }
    stop();
    for file in [daemon(), agent("approver"), agent("app")] {
        if fs::remove_file(&file).is_ok() {
            println!("Removed {}", file.display());
        }
    }
    for (link, target) in links() {
        if fs::read_link(&link).is_ok_and(|to| to == target) && unlink(&link) {
            println!("Removed {}", link.display());
        }
    }
    let _ = fs::remove_dir_all(Path::new(MAC_DIR).join("run"));
    match fs::remove_dir_all(app()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", app().display())),
        _ => println!("Removed {}", app().display()),
    }
    if erase {
        // The account stays with its files, because another one could get its number.
        remove_keys(text(&Path::new(MAC_DIR).join("keys"))?)?;
        let _ = fs::remove_dir(MAC_DIR);
        for kind in ["/Users", "/Groups"] {
            let _ = run("/usr/bin/dscl", &[".", "-delete", &format!("{kind}/{USER}")]);
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_number_that_nobody_has() {
        let users = "_www                     70\n_mac390      390\nme     501\n";
        let groups = "staff 20\ncom.apple.x 389\n";
        assert_eq!(free(&(users.to_owned() + groups)), Some(388));
        let all: String = NUMBERS.map(|n| format!("x {n}\n")).collect();
        assert_eq!(free(&all), None);
    }

    #[test]
    fn launchd_can_read_the_files() {
        let requirement = r#"identifier "a" and certificate 1[field] /* <exists> & */"#;
        let texts = [daemon_plist("/A & B/secretd", requirement), agent_plist("x.app", "/A/app", false)];
        for (i, text) in texts.iter().enumerate() {
            let file = env::temp_dir().join(format!("launchd-{}-{i}.plist", std::process::id()));
            fs::write(&file, text).unwrap();
            let path = file.to_str().unwrap();
            run("/usr/bin/plutil", &["-lint", path]).unwrap();
            let get = |key| run("/usr/bin/plutil", &["-extract", key, "raw", path]).unwrap();
            if i == 0 {
                assert_eq!(get("ProgramArguments.0").trim(), "/A & B/secretd");
                assert_eq!(get("ProgramArguments.1").trim(), requirement);
                assert_eq!(get("UserName").trim(), USER);
            } else {
                assert_eq!(get("KeepAlive").trim(), "false");
            }
            fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn reads_what_a_program_is_signed_with() {
        assert!(requirement(&env::current_exe().unwrap()).unwrap().starts_with("cdhash H\""));
        assert!(requirement(Path::new("/bin/ls")).unwrap().contains("com.apple.ls"));
        assert!(requirement(Path::new("/etc/hosts")).is_err());
    }
}
