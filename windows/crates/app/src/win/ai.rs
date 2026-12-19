//! Reaching the AI service the user set up (#123) on Windows: through WinINet, as the update check does, so through the
//! proxy of Windows' Internet settings; and keeping its key in Credential Manager.

use std::ffi::c_void;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
use windows::Win32::Networking::WinInet::{
    HttpOpenRequestW, HttpQueryInfoW, HttpSendRequestW, InternetCloseHandle, InternetConnectW, InternetOpenW, InternetReadFile,
    InternetSetOptionW, HTTP_QUERY_FLAG_NUMBER, HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_NO_AUTH, INTERNET_FLAG_NO_AUTO_REDIRECT,
    INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_NO_COOKIES, INTERNET_FLAG_NO_UI, INTERNET_FLAG_RELOAD, INTERNET_FLAG_SECURE,
    INTERNET_OPEN_TYPE_DIRECT, INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT, INTERNET_OPTION_RECEIVE_TIMEOUT,
    INTERNET_OPTION_SEND_TIMEOUT, INTERNET_SERVICE_HTTP,
};
use windows::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};

use diffcode_ui::ai_api::{
    ApiKey, HttpPost, KeyPlace, KeyStore, PostError, PostRequest, ANSWER_LIMIT, ANSWER_SECONDS, CONNECT_SECONDS,
};
use diffcode_ui::core::git::CancelToken;

// MARK: - The request

pub fn http_post() -> HttpPost {
    Arc::new(post)
}

/// The WinINet handles of one request, closed once: by the request when it is done, or by whoever gives up on it, which
/// is how a call waiting inside WinINet is made to return.
#[derive(Default)]
struct Handles {
    open: Mutex<(bool, Vec<usize>)>,
}

impl Handles {
    /// Takes charge of `handle`; None when it is null (the call failed) or the request was given up.
    fn keep(&self, handle: *mut c_void) -> Option<*mut c_void> {
        if handle.is_null() {
            return None;
        }
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if open.0 {
            unsafe {
                let _ = InternetCloseHandle(handle);
            }
            return None;
        }
        open.1.push(handle as usize);
        Some(handle)
    }

    fn close(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.0 = true;
        // The request before the connection, and that before the session.
        for handle in std::mem::take(&mut open.1).into_iter().rev() {
            unsafe {
                let _ = InternetCloseHandle(handle as *const c_void);
            }
        }
    }
}

/// The request runs on a thread of its own, so that stopping it returns at once.
fn post(request: &PostRequest, cancel: &CancelToken) -> Result<(u16, Vec<u8>), PostError> {
    let handles = Arc::new(Handles::default());
    let (tx, rx) = mpsc::channel();
    let work = PostRequest { url: request.url.clone(), key: request.key.clone(), body: request.body.clone() };
    let held = handles.clone();
    std::thread::spawn(move || {
        let result = send(&work, &held);
        held.close();
        let _ = tx.send(result);
    });
    let end = Instant::now() + Duration::from_secs((CONNECT_SECONDS + ANSWER_SECONDS) as u64);
    loop {
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(PostError::Other("the request ended early".into())),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let stopped = cancel.is_cancelled();
        if stopped || Instant::now() > end {
            handles.close();
            return Err(if stopped { PostError::Cancelled } else { PostError::Timeout });
        }
    }
}

fn send(request: &PostRequest, handles: &Handles) -> Result<(u16, Vec<u8>), PostError> {
    // WinINet's own codes (wininet.h).
    let failed = || match unsafe { GetLastError() }.0 {
        12002 => PostError::Timeout,
        12007 => PostError::Host,
        12029..=12031 => PostError::Connect,
        12037 | 12038 | 12044 | 12045 | 12055 | 12057 | 12157 | 12169 | 12170 | 12175 => PostError::Secure,
        code => PostError::Other(format!("WinINet {code}")),
    };
    let url = &request.url;
    unsafe {
        let agent = HSTRING::from(format!("DiffCode/{}", env!("CARGO_PKG_VERSION")));
        // A service on this computer is reached directly, whatever the proxy.
        let access = if url.is_loopback() { INTERNET_OPEN_TYPE_DIRECT } else { INTERNET_OPEN_TYPE_PRECONFIG };
        let session = handles.keep(InternetOpenW(&agent, access.0, PCWSTR::null(), PCWSTR::null(), 0)).ok_or_else(failed)?;
        for (option, seconds) in [
            (INTERNET_OPTION_CONNECT_TIMEOUT, CONNECT_SECONDS),
            (INTERNET_OPTION_SEND_TIMEOUT, ANSWER_SECONDS),
            (INTERNET_OPTION_RECEIVE_TIMEOUT, ANSWER_SECONDS),
        ] {
            let milliseconds = seconds * 1000;
            let _ = InternetSetOptionW(Some(session), option, Some(&milliseconds as *const u32 as *const _), 4);
        }
        let host = HSTRING::from(if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() });
        let connection = handles
            .keep(InternetConnectW(session, &host, url.port(), PCWSTR::null(), PCWSTR::null(), INTERNET_SERVICE_HTTP, 0, None))
            .ok_or_else(failed)?;
        let mut flags = INTERNET_FLAG_RELOAD
            | INTERNET_FLAG_NO_CACHE_WRITE
            | INTERNET_FLAG_NO_COOKIES
            | INTERNET_FLAG_NO_UI
            | INTERNET_FLAG_NO_AUTH
            | INTERNET_FLAG_NO_AUTO_REDIRECT;
        if url.secure {
            flags |= INTERNET_FLAG_SECURE;
        }
        let path = HSTRING::from(url.path.as_str());
        let http = handles
            .keep(HttpOpenRequestW(connection, w!("POST"), &path, PCWSTR::null(), PCWSTR::null(), None, flags, None))
            .ok_or_else(failed)?;
        let mut headers = String::from("Content-Type: application/json\r\nAccept: application/json\r\n");
        if let Some(key) = &request.key {
            headers += &format!("Authorization: Bearer {}\r\n", key.expose());
        }
        let headers: Vec<u16> = headers.encode_utf16().collect();
        HttpSendRequestW(http, Some(&headers), Some(request.body.as_ptr() as *const _), request.body.len() as u32).map_err(|_| failed())?;
        let mut status = 0u32;
        let mut len = 4u32;
        HttpQueryInfoW(http, HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER, Some(&mut status as *mut u32 as *mut _), &mut len, None)
            .map_err(|_| failed())?;
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            InternetReadFile(http, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read).map_err(|_| failed())?;
            if read == 0 {
                return Ok((status as u16, body));
            }
            body.extend_from_slice(&buf[..read as usize]);
            if body.len() > ANSWER_LIMIT {
                return Err(PostError::Other("the answer is too large".into()));
            }
        }
    }
}

// MARK: - The key

/// Keys in Credential Manager, under "DiffCode AI: https://api.example.com" among the Windows credentials.
pub struct CredentialManager {
    prefix: String,
}

pub fn key_store() -> Arc<dyn KeyStore> {
    Arc::new(CredentialManager { prefix: "DiffCode AI: ".into() })
}

impl CredentialManager {
    fn target(&self, account: &str) -> HSTRING {
        HSTRING::from(format!("{}{account}", self.prefix))
    }
}

impl KeyStore for CredentialManager {
    fn read(&self, account: &str) -> Result<Option<ApiKey>, String> {
        unsafe {
            let mut found: *mut CREDENTIALW = std::ptr::null_mut();
            match CredReadW(&self.target(account), CRED_TYPE_GENERIC, None, &mut found) {
                Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
                Err(e) => return Err(e.message()),
                Ok(()) => {}
            }
            let credential = &*found;
            let bytes = if credential.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(credential.CredentialBlob, credential.CredentialBlobSize as usize).to_vec()
            };
            CredFree(found as *const _);
            Ok(String::from_utf8(bytes).ok().as_deref().and_then(ApiKey::new))
        }
    }

    fn save(&self, account: &str, key: &ApiKey) -> Result<KeyPlace, String> {
        let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
        let mut target = wide(&format!("{}{account}", self.prefix));
        let mut user = wide("DiffCode");
        let mut blob = key.expose().as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            UserName: PWSTR(user.as_mut_ptr()),
            CredentialBlob: blob.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            // Stays on this computer, for this user.
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        unsafe { CredWriteW(&credential, 0) }.map(|()| KeyPlace::System).map_err(|e| e.message())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        match unsafe { CredDeleteW(&self.target(account), CRED_TYPE_GENERIC, None) } {
            Err(e) if e.code() != ERROR_NOT_FOUND.to_hresult() => Err(e.message()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wininet_asks_a_service_and_reads_every_answer() {
        crate::mock_service::check(&http_post());
    }

    #[test]
    fn credential_manager_keeps_the_key() {
        // Names of the test's own, gone at its end.
        let keys = CredentialManager { prefix: format!("DiffCode test {}: ", std::process::id()) };
        let (one, two) = (ApiKey::new("sk-test-1").unwrap(), ApiKey::new("sk-test-2").unwrap());
        assert_eq!(keys.read("https://a"), Ok(None));
        assert_eq!(keys.save("https://a", &one), Ok(KeyPlace::System));
        assert_eq!(keys.read("https://a"), Ok(Some(one)));
        assert_eq!(keys.save("https://a", &two), Ok(KeyPlace::System));
        let read = keys.read("https://a");
        let other = keys.read("https://b");
        assert_eq!(keys.delete("https://a"), Ok(()));
        assert_eq!(read, Ok(Some(two)));
        assert_eq!(other, Ok(None));
        assert_eq!(keys.read("https://a"), Ok(None));
        assert_eq!(keys.delete("https://a"), Ok(()));
    }
}
