//! Local channel between host and engine. Unix: domain socket (0600) in a 0700
//! directory with a peer UID check. Windows: named pipe whose DACL grants access only
//! to the current user, remote clients rejected. No TCP/UDP ports.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use easytools_protocol as p;
use easytools_protocol::{ErrorBody, ErrorCode, RawRequest, Response};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::elog;
use crate::engine::Engine;

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > p::MAX_REQUEST_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).await?;
    Ok(Some(buf))
}

fn response_bytes(resp: &Response) -> Arc<Vec<u8>> {
    let mut bytes = serde_json::to_vec(resp).unwrap_or_default();
    if bytes.len() > p::MAX_RESPONSE_BYTES {
        bytes = serde_json::to_vec(&Response::err(
            resp.id.clone(),
            ErrorBody::new(
                ErrorCode::PayloadTooLarge,
                "response exceeds 1 MiB; use paging",
            ),
        ))
        .unwrap();
    }
    Arc::new(bytes)
}

pub async fn serve_conn<S>(engine: Arc<Engine>, stream: S)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::channel::<Arc<Vec<u8>>>(512);
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            let mut frame = Vec::with_capacity(m.len() + 4);
            frame.extend_from_slice(&(m.len() as u32).to_le_bytes());
            frame.extend_from_slice(&m);
            if wr.write_all(&frame).await.is_err() || wr.flush().await.is_err() {
                break;
            }
        }
    });
    let mut forwarder: Option<tokio::task::JoinHandle<()>> = None;
    let mut client = String::from("?");
    loop {
        let frame = tokio::select! {
            f = read_frame(&mut rd) => f,
            _ = engine.shutdown.cancelled() => break,
        };
        let bytes = match frame {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(e) => {
                let _ = tx
                    .send(response_bytes(&Response::err(
                        "?",
                        ErrorBody::new(ErrorCode::PayloadTooLarge, e.to_string()),
                    )))
                    .await;
                break;
            }
        };
        engine.touch();
        let raw: RawRequest = match serde_json::from_slice(&bytes) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx
                    .send(response_bytes(&Response::err(
                        "?",
                        ErrorBody::new(
                            ErrorCode::BadRequest,
                            format!("invalid JSON envelope: {e}"),
                        ),
                    )))
                    .await;
                continue;
            }
        };
        let attached = forwarder.is_some();
        let cmd = match p::Command::parse(&raw, !attached) {
            Ok(c) => c,
            Err(e) => {
                let _ = tx
                    .send(response_bytes(&Response::err(
                        raw.id.clone(),
                        ErrorBody::new(e.code, e.message),
                    )))
                    .await;
                continue;
            }
        };
        if !attached {
            // The first message must come from the host and identify the browser.
            let p::Command::Attach(a) = &cmd else {
                let _ = tx
                    .send(response_bytes(&Response::err(
                        raw.id,
                        ErrorBody::new(ErrorCode::Forbidden, "attach required"),
                    )))
                    .await;
                break;
            };
            client = format!(
                "{:?}:{}",
                a.browser,
                a.extension_id.chars().take(80).collect::<String>()
            );
            elog!("client attached: {client}");
            let mut events = engine.events.subscribe();
            let tx2 = tx.clone();
            forwarder = Some(tokio::spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(ev) => {
                            if tx2.send(ev).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            }));
            let _ = tx
                .send(response_bytes(&Response::ok(raw.id, serde_json::json!({}))))
                .await;
            continue;
        }
        let engine2 = engine.clone();
        let tx2 = tx.clone();
        engine.in_flight.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            let resp = match engine2.handle(cmd).await {
                Ok(v) => Response::ok(raw.id, v),
                Err(e) => Response::err(raw.id, e),
            };
            engine2.in_flight.fetch_sub(1, Ordering::SeqCst);
            engine2.touch();
            let _ = tx2.send(response_bytes(&resp)).await;
        });
    }
    elog!("client detached: {client}");
    if let Some(f) = forwarder {
        f.abort();
    }
    drop(tx);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), writer).await;
}

#[cfg(unix)]
pub async fn listen(engine: Arc<Engine>) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = p::local::runtime_dir();
    std::fs::create_dir_all(&dir)?;
    let meta = std::fs::metadata(&dir)?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if meta.uid() != uid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "socket directory owned by another user",
        ));
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let path = p::local::socket_path();
    let _ = std::fs::remove_file(&path); // we hold the instance lock: any socket here is stale
    // SAFETY: umask is process-wide; set around bind only.
    let old = unsafe { libc::umask(0o077) };
    let listener = tokio::net::UnixListener::bind(&path);
    unsafe { libc::umask(old) };
    let listener = listener?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    elog!("listening on {}", path.display());
    loop {
        tokio::select! {
            r = listener.accept() => {
                let Ok((stream, _)) = r else { continue };
                match stream.peer_cred() {
                    Ok(c) if c.uid() == uid => {}
                    _ => { elog!("rejected connection from another user"); continue; }
                }
                tokio::spawn(serve_conn(engine.clone(), stream));
            }
            _ = engine.shutdown.cancelled() => break,
        }
    }
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[cfg(windows)]
mod pipe {
    use std::ffi::c_void;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    /// Security descriptor owned for the listener's lifetime, freed on drop. All raw
    /// pointers stay inside these synchronous helpers, so the async listener is `Send`.
    pub struct Security(PSECURITY_DESCRIPTOR);
    // SAFETY: LocalAlloc'd memory that is only read after creation; not tied to a thread.
    unsafe impl Send for Security {}
    unsafe impl Sync for Security {}
    impl Drop for Security {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(self.0) };
        }
    }

    /// Protected DACL: full access for the given user only.
    pub fn current_user_only(sid: &str) -> std::io::Result<Security> {
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: valid null-terminated SDDL string and out-pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Security(sd))
    }

    pub fn create(name: &str, sec: &Security, first: bool) -> std::io::Result<NamedPipeServer> {
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sec.0,
            bInheritHandle: 0,
        };
        // SAFETY: `sa` and the descriptor it points to outlive the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .max_instances(64)
                .create_with_security_attributes_raw(
                    name,
                    &mut sa as *mut SECURITY_ATTRIBUTES as *mut c_void,
                )
        }
    }
}

#[cfg(windows)]
pub async fn listen(engine: Arc<Engine>) -> std::io::Result<()> {
    let name = p::local::pipe_name();
    let sid = p::local::win::current_user_sid().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "cannot read user SID")
    })?;
    let sec = pipe::current_user_only(&sid)?;
    let mut server = pipe::create(&name, &sec, true)?;
    elog!("listening on {name}");
    loop {
        tokio::select! {
            r = server.connect() => {
                if r.is_err() { server = pipe::create(&name, &sec, false)?; continue; }
                let next = pipe::create(&name, &sec, false)?;
                let client = std::mem::replace(&mut server, next);
                tokio::spawn(serve_conn(engine.clone(), client));
            }
            _ = engine.shutdown.cancelled() => break,
        }
    }
    Ok(())
}
