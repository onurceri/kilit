use super::wait_until_ready;
use crate::Result;
use kilit_protocol::brand::{COMMAND, ID, NAME};
use kilit_protocol::{Request, Response};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;
use std::{env, fs, thread};
use windows_service::service::{
    ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

const SERVICE: &str = "secretd";
const ACCOUNT: &str = r"NT SERVICE\secretd";
const RUN: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run";

/// Only administrators can write here, so an agent cannot replace the programs.
fn folder() -> Result<PathBuf> {
    Ok(PathBuf::from(env::var_os("ProgramFiles").ok_or("ProgramFiles is not set")?).join(ID))
}

fn manager() -> Result<ServiceManager> {
    let access = ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE;
    ServiceManager::local_computer(None::<&str>, access).map_err(|_| {
        format!("this sets up a system service; run `{COMMAND} service` in a terminal opened as administrator")
    })
}

pub fn install() -> Result<ExitCode> {
    let manager = manager()?;
    stop(&manager)?;
    let me = env::current_exe().map_err(|e| e.to_string())?;
    let (folder, data) = (folder()?, folder()?.join("data"));
    fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    let command = format!("{COMMAND}.exe");
    for (from, to) in [("secretd.exe", "secretd.exe"), ("kilit.exe", &command), ("kilit-app.exe", "kilit-app.exe")] {
        let (from, to) = (me.with_file_name(from), folder.join(to));
        if from != to && (from.exists() || !from.ends_with("kilit-app.exe")) {
            fs::copy(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
        }
    }

    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::CHANGE_CONFIG;
    let info = ServiceInfo {
        name: SERVICE.into(),
        display_name: NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: folder.join("secretd.exe"),
        launch_arguments: vec![],
        dependencies: vec![],
        account_name: Some(OsString::from(ACCOUNT)),
        account_password: None,
    };
    let service = match manager.open_service(SERVICE, access) {
        Ok(service) => service,
        Err(_) => manager.create_service(&info, access).map_err(|e| format!("cannot create the service: {e:?}"))?,
    };
    // After the service exists, because that creates its account.
    let data = data.to_str().ok_or("the install path is not valid Unicode")?;
    let grant = [format!("{ACCOUNT}:(OI)(CI)F"), "*S-1-5-18:(OI)(CI)F".into()];
    run("icacls", &[data, "/inheritance:r", "/grant:r", &grant[0], "/grant:r", &grant[1]])?;
    service.start::<&str>(&[]).map_err(|e| format!("cannot start the service: {e:?}"))?;
    wait_until_ready()?;

    let app = folder.join("kilit-app.exe");
    if app.exists() {
        run("reg", &["add", RUN, "/v", ID, "/t", "REG_SZ", "/d", &format!("\"{}\"", app.display()), "/f"])?;
    }
    println!("Now confirm with Windows Hello, which will protect every approval.");
    let (credential, public_key) = kilit_client::enroll()?;
    match kilit_client::call(&Request::Enroll { credential, public_key })? {
        Response::Done => {}
        other => return Err(kilit_client::unexpected(other)),
    }
    println!("Done. Add {} to PATH, and sign in again to start the window.", folder.display());
    Ok(ExitCode::SUCCESS)
}

pub const KEPT: &str = "Saved keys stay in the program's folder, and are there again after a new installation.";

pub fn check_uninstall() -> Result<()> {
    manager().map(|_| ()).map_err(|_| format!("run `{COMMAND} uninstall` in a terminal opened as administrator"))
}

pub fn remove_everything(erase: bool) -> Result<()> {
    let manager = manager()?;
    stop(&manager)?;
    if let Ok(service) = manager.open_service(SERVICE, ServiceAccess::DELETE) {
        service.delete().map_err(|e| format!("cannot delete the service: {e:?}"))?;
    }
    let _ = run("reg", &["delete", RUN, "/v", ID, "/f"]);
    let folder = folder()?;
    let app = folder.join("kilit-app.exe");
    let close = format!(
        "Get-Process kilit-app -ErrorAction Ignore | Where-Object Path -eq '{}' | Stop-Process -Force",
        app.display()
    );
    let _ = run("powershell", &["-NoProfile", "-Command", &close]);
    let data = folder.join("data");
    if erase && data.exists() {
        // Only the service's account can open it, so administrators first allow themselves to.
        let path = data.to_str().ok_or("the install path is not valid Unicode")?;
        run("icacls", &[path, "/grant", "*S-1-5-32-544:(OI)(CI)F"])?;
        fs::remove_dir_all(&data).map_err(|e| format!("{path}: {e}"))?;
    }
    for _ in 0..20 {
        // The programs need a moment to end.
        if ["secretd.exe", "kilit-app.exe"]
            .iter()
            .all(|f| !folder.join(f).exists() || fs::remove_file(folder.join(f)).is_ok())
        {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    // A running program cannot delete itself, so a shell does it a moment later.
    let me = folder.join(format!("{COMMAND}.exe"));
    let later =
        format!("Start-Sleep 2; Remove-Item -Force '{}'; [IO.Directory]::Delete('{}')", me.display(), folder.display());
    Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &later])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot remove {}: {e}", folder.display()))?;
    println!("Removed {}. If you added it to PATH, take it out there", folder.display());
    Ok(())
}

fn stop(manager: &ServiceManager) -> Result<()> {
    let Ok(service) = manager.open_service(SERVICE, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP) else {
        return Ok(());
    };
    let _ = service.stop();
    for _ in 0..100 {
        if service.query_status().is_ok_and(|s| s.current_state == ServiceState::Stopped) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("the service does not stop".into())
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}
