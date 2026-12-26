use base64::prelude::*;
use kilit_protocol::Proof;
use kilit_protocol::brand::{ID, NAME};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_service::service::ServiceAccess;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, HWND};
use windows_sys::Win32::Networking::WindowsWebServices::*;
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Console::GetConsoleWindow;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub type Stream = File;

pub const PIPE: &str = kilit_protocol::brand::PIPE;

pub fn connect() -> io::Result<Stream> {
    let mut tries = 0;
    let pipe = loop {
        // The service may see who we are, but not act as us.
        match OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(PIPE) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && tries < 50 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            other => break other?,
        }
    };
    let mut server = 0;
    // SAFETY: the handle is open.
    unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) };
    // Any program can create a pipe with this name while the service is stopped.
    if service_pid().map_err(io::Error::other)? != Some(server) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "another program pretends to be it"));
    }
    Ok(pipe)
}

fn service_pid() -> windows_service::Result<Option<u32>> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    Ok(manager.open_service("secretd", ServiceAccess::QUERY_STATUS)?.query_status()?.process_id)
}

pub fn with_terminal_prompt<T>(f: impl FnOnce() -> T) -> T {
    f()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn window() -> HWND {
    // SAFETY: these calls have no preconditions.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() { GetConsoleWindow() } else { window }
    }
}

fn client_data(kind: &str, challenge: &[u8]) -> Vec<u8> {
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(challenge);
    format!(r#"{{"type":"webauthn.{kind}","challenge":"{challenge}","origin":"{ID}"}}"#).into_bytes()
}

fn signed(json: &mut [u8]) -> WEBAUTHN_CLIENT_DATA {
    WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: json.len() as u32,
        pbClientDataJSON: json.as_mut_ptr(),
        pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
    }
}

/// Has Windows Hello sign the challenge. An empty proof means that the human said no.
pub fn prove(credential: &[u8], challenge: &[u8], _: &str) -> Proof {
    let (relying_party, mut json, mut id) = (wide(ID), client_data("get", challenge), credential.to_vec());
    let data = signed(&mut json);
    let mut allowed = WEBAUTHN_CREDENTIAL {
        dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
        cbId: id.len() as u32,
        pbId: id.as_mut_ptr(),
        pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
    };
    let mut assertion = null_mut();
    // SAFETY: every pointer refers to a local that outlives the call. A result
    // is read before it is freed.
    unsafe {
        let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
            dwVersion: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_1,
            dwTimeoutMilliseconds: 60_000,
            CredentialList: WEBAUTHN_CREDENTIALS { cCredentials: 1, pCredentials: &mut allowed },
            dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
            dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
            ..std::mem::zeroed()
        };
        let result =
            WebAuthNAuthenticatorGetAssertion(window(), relying_party.as_ptr(), &data, &options, &mut assertion);
        if result != 0 || assertion.is_null() {
            return Proof::default();
        }
        let a = &*assertion;
        let proof = Proof {
            authenticator_data: bytes(a.pbAuthenticatorData, a.cbAuthenticatorData),
            signature: bytes(a.pbSignature, a.cbSignature),
            client_data: json,
        };
        WebAuthNFreeAssertion(assertion);
        proof
    }
}

/// Creates a Windows Hello credential. Returns its id and its public key in COSE form.
pub fn enroll() -> Result<(Vec<u8>, Vec<u8>), String> {
    let (relying_party, name) = (wide(ID), wide(NAME));
    let rp = WEBAUTHN_RP_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
        pwszId: relying_party.as_ptr(),
        pwszName: name.as_ptr(),
        pwszIcon: null(),
    };
    let mut user_id = *b"owner";
    let user = WEBAUTHN_USER_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
        cbId: user_id.len() as u32,
        pbId: user_id.as_mut_ptr(),
        pwszName: name.as_ptr(),
        pwszIcon: null(),
        pwszDisplayName: name.as_ptr(),
    };
    let algorithm = |alg| WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
        dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
        pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
        lAlg: alg,
    };
    let mut algorithms = [
        algorithm(WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256),
        algorithm(WEBAUTHN_COSE_ALGORITHM_RSASSA_PKCS1_V1_5_WITH_SHA256),
    ];
    let algorithms = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS {
        cCredentialParameters: 2,
        pCredentialParameters: algorithms.as_mut_ptr(),
    };
    let mut json = client_data("create", b"enrollment");
    let data = signed(&mut json);
    let mut made = null_mut();
    // SAFETY: every pointer refers to a local that outlives the call. A result
    // is read before it is freed.
    let authenticator_data = unsafe {
        let options = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
            dwVersion: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_1,
            dwTimeoutMilliseconds: 60_000,
            dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
            dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
            dwAttestationConveyancePreference: WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
            ..std::mem::zeroed()
        };
        let result = WebAuthNAuthenticatorMakeCredential(window(), &rp, &user, &algorithms, &data, &options, &mut made);
        if result != 0 || made.is_null() {
            return Err("Windows Hello was not confirmed. Set it up in Settings > Accounts > Sign-in options".into());
        }
        let result = bytes((*made).pbAuthenticatorData, (*made).cbAuthenticatorData);
        WebAuthNFreeCredentialAttestation(made);
        result
    };
    split(&authenticator_data).ok_or_else(|| "Windows Hello gave an unusable answer".into())
}

/// Credential id and public key: they follow 37 bytes of header and 16 of model id.
fn split(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let length = u16::from_be_bytes(data.get(53..55)?.try_into().ok()?).into();
    let (id, key) = data.get(55..)?.split_at_checked(length)?;
    Some((id.to_vec(), key.to_vec()))
}

/// # Safety
/// `data` must point to `length` readable bytes, or be null.
unsafe fn bytes(data: *const u8, length: u32) -> Vec<u8> {
    if data.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(data, length as usize) }.to_vec() }
}
