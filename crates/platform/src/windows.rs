use crate::{PAUSE, WAIT, requester, webauthn};
use kilit_core::{Approver, FileVault, Listener, Peer, Service, Upstream, serve};
use kilit_protocol::Proof;
use kilit_protocol::brand::{COMMAND, ID};
use std::collections::HashMap;
use std::ffi::{OsString, c_void};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::{env, fs, io, mem, slice};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY,
    TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::{GetNamedPipeClientProcessId, ImpersonateNamedPipeClient};
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

const NAME: &str = "secretd";

windows_service::define_windows_service!(entry, service_main);

/// Runs as its own service account, for every user of the computer.
pub fn run() -> io::Result<()> {
    windows_service::service_dispatcher::start(NAME, entry).map_err(io::Error::other)
}

fn service_main(_: Vec<OsString>) {
    let status = |current_state, exit: u32| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted: ServiceControlAccept::STOP,
        exit_code: ServiceExitCode::Win32(exit),
        checkpoint: 0,
        wait_hint: Default::default(),
        process_id: None,
    };
    let stop = Arc::new(tokio::sync::Notify::new());
    let stopper = stop.clone();
    let handler = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop => {
            stopper.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    });
    let Ok(handler) = handler else { return };
    let result = tokio::runtime::Runtime::new().and_then(|runtime| {
        runtime.block_on(async {
            let (pipe, service) = (Pipe::new()?, service()?);
            let _ = handler.set_service_status(status(ServiceState::Running, 0));
            tokio::select! {
                () = serve(pipe, service) => {}
                () = stop.notified() => {}
            }
            Ok(())
        })
    });
    let _ = handler.set_service_status(status(ServiceState::Stopped, result.is_err().into()));
}

fn service() -> io::Result<Service> {
    // The installer lets only this service's account into the directory.
    let data = env::current_exe()?.with_file_name("data");
    let (vaults, users) = (data.clone(), data.clone());
    Ok(Service {
        open_vault: Box::new(move |sid| Ok(Arc::new(FileVault::new(vaults.join(sid), seal, unseal)?))),
        history: Box::new(move |sid| users.join(sid).join("history")),
        approver: Arc::new(Hello { data }),
        upstream: Upstream::system(),
        wait: WAIT,
        pause: PAUSE,
    })
}

/// Windows Hello runs in the human's session, which a service cannot reach. So
/// the client asks for it and the service checks the signature.
struct Hello {
    data: PathBuf,
}

impl Hello {
    fn file(&self, peer: &Peer) -> PathBuf {
        self.data.join(format!("{}.hello.json", peer.user))
    }
}

impl Approver for Hello {
    /// The Hello prompt cannot show our reason, so the window shows it first.
    fn direct(&self) -> bool {
        false
    }

    fn authenticate(&self, peer: &Peer, reason: &str) -> Result<bool, String> {
        let missing = || format!("Windows Hello is not set up; as administrator, run: {COMMAND} service install");
        let saved = fs::read(self.file(peer)).map_err(|_| missing())?;
        let (credential, public_key): (Vec<u8>, Vec<u8>) = serde_json::from_slice(&saved).map_err(|_| missing())?;
        let mut challenge = [0; 32];
        aws_lc_rs::rand::fill(&mut challenge).map_err(|e| e.to_string())?;
        let proof: Option<Proof> = peer.prove(credential, challenge.to_vec(), reason);
        Ok(proof.is_some_and(|p| webauthn::verify(ID, &public_key, &challenge, &p)))
    }

    fn enroll(&self, peer: &Peer, credential: Vec<u8>, public_key: Vec<u8>) -> Result<(), String> {
        // Otherwise an agent could register a key of its own.
        if !peer.admin {
            return Err("only an administrator can do this".into());
        }
        let data = serde_json::to_vec(&(credential, public_key)).map_err(|e| e.to_string())?;
        fs::write(self.file(peer), data).map_err(|e| e.to_string())
    }
}

struct Pipe {
    next: NamedPipeServer,
}

impl Pipe {
    fn new() -> io::Result<Self> {
        Ok(Self { next: create(true)? })
    }
}

/// Local signed-in users may connect; only this service may create instances.
fn create(first: bool) -> io::Result<NamedPipeServer> {
    let sddl = wide("D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;OW)(A;;0x12019b;;;IU)");
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: the pointers are valid for the calls, and Windows copies the descriptor.
    unsafe {
        let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        );
        if made == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let pipe = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(kilit_client::PIPE, (&raw mut attributes).cast());
        LocalFree(descriptor);
        pipe
    }
}

impl Listener for Pipe {
    type Stream = NamedPipeServer;

    async fn accept(&mut self) -> io::Result<(NamedPipeServer, Peer)> {
        loop {
            self.next.connect().await?;
            let pipe = mem::replace(&mut self.next, create(false)?);
            if let Ok(peer) = identify(&pipe) {
                return Ok((pipe, peer));
            }
        }
    }
}

fn identify(pipe: &NamedPipeServer) -> io::Result<Peer> {
    let handle = pipe.as_raw_handle() as HANDLE;
    let mut pid = 0;
    let mut token: HANDLE = null_mut();
    // SAFETY: the handles are valid, and impersonation ends before anything else runs.
    let opened = unsafe {
        GetNamedPipeClientProcessId(handle, &mut pid);
        if ImpersonateNamedPipeClient(handle) == 0 {
            return Err(io::Error::last_os_error());
        }
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
        let error = io::Error::last_os_error();
        if RevertToSelf() == 0 {
            // Going on with the client's rights would be wrong.
            std::process::abort();
        }
        if opened == 0 { Err(error) } else { Ok(()) }
    };
    opened?;
    let result = user(token);
    // SAFETY: we own the token.
    unsafe { CloseHandle(token) };
    let (user, admin) = result?;
    Ok(Peer::new(user, Some(pid), admin, describe(pid)))
}

/// The user's SID, and whether the process is elevated.
fn user(token: HANDLE) -> io::Result<(String, bool)> {
    // u64 keeps the buffer aligned for the structures.
    let mut buffer = [0u64; 32];
    let mut length = 0;
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut text = null_mut();
    // SAFETY: the buffers have the given sizes, and TOKEN_USER points into `buffer`.
    unsafe {
        let size = mem::size_of_val(&buffer) as u32;
        let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size, &mut length) != 0
            && GetTokenInformation(
                token,
                TokenElevation,
                (&raw mut elevation).cast(),
                mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut length,
            ) != 0
            && ConvertSidToStringSidW((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) != 0;
        if !ok {
            return Err(io::Error::last_os_error());
        }
        let length = (0..).take_while(|i| *text.add(*i) != 0).count();
        let sid = String::from_utf16_lossy(slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok((sid, elevation.TokenIsElevated != 0))
    }
}

/// Encrypts for this computer, so that a copy of the disk is not enough.
/// Against other programs, the directory's permissions protect.
fn seal(data: &[u8]) -> Result<Vec<u8>, String> {
    crypt(data, |input, output| {
        // SAFETY: `crypt` passes valid pointers.
        unsafe { CryptProtectData(input, null(), null(), null(), null(), FLAGS, output) }
    })
}

fn unseal(data: &[u8]) -> Result<Vec<u8>, String> {
    crypt(data, |input, output| {
        // SAFETY: `crypt` passes valid pointers.
        unsafe { CryptUnprotectData(input, null_mut(), null(), null(), null(), FLAGS, output) }
    })
}

const FLAGS: u32 = CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN;

fn crypt(
    data: &[u8],
    call: impl Fn(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> i32,
) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    if call(&input, &mut output) == 0 {
        return Err(format!("Windows data protection: {}", io::Error::last_os_error()));
    }
    // SAFETY: on success Windows returns a buffer of this size, which we free.
    unsafe {
        let result = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast::<c_void>());
        Ok(result)
    }
}

fn describe(pid: u32) -> String {
    let processes = processes();
    let mut next = Some(pid);
    requester(std::iter::from_fn(move || {
        let (parent, name) = processes.get(&next.take()?)?;
        next = Some(*parent);
        Some(Path::new(name).file_stem()?.to_str()?.to_owned())
    }))
}

/// Every process with its parent and program name.
fn processes() -> HashMap<u32, (u32, String)> {
    let mut map = HashMap::new();
    // SAFETY: the entry has the size it declares, and we close the snapshot.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return map;
        }
        let mut entry: PROCESSENTRY32W = mem::zeroed();
        entry.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            map.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    map
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_data_opens_again() {
        let sealed = seal(b"secret-value").unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(unseal(&sealed).unwrap(), b"secret-value");
    }

    #[test]
    fn describes_a_running_process() {
        assert_ne!(describe(std::process::id()), "unknown program");
    }

    #[tokio::test]
    async fn knows_who_connects() {
        let mut pipe = Pipe::new().unwrap();
        let client = std::thread::spawn(|| {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new().read(true).write(true).security_qos_flags(0x0001_0000).open(kilit_client::PIPE)
        });
        let (_, peer) = pipe.accept().await.unwrap();
        client.join().unwrap().unwrap();
        assert!(peer.user.starts_with("S-1-5-") && peer.pid == Some(std::process::id()));
    }
}
