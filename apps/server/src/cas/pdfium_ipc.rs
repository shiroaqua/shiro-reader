//! Worker-side IPC framing and read-only container FD transfer (`SCM_RIGHTS` on Unix,
//! duplicated handle framing on Windows) for the isolated PDFium sandbox subprocess.
//! Unix wire format: 4B big-endian `u32` length + 1 `SCM_RIGHTS` FD via `recvmsg`, then JSON body.

use std::{fs::File, io::{self, ErrorKind, Read, Write}};
#[cfg(unix)] use std::os::{fd::{AsRawFd, FromRawFd, OwnedFd, RawFd}, unix::net::UnixStream};
#[cfg(windows)] use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
use crate::{ServerError, cas::pdfium_worker::{PdfSandboxIpcRequest, PdfSandboxIpcResponse}};

pub(crate) const ENV_PDFIUM_IPC_FD: &str = "SHIRO_PDFIUM_IPC_FD";
const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
#[cfg(unix)] type IpcStream = UnixStream;
#[cfg(windows)] type IpcStream = File;

fn sandbox_err(detail: impl Into<String>) -> ServerError { ServerError::SandboxFailure { detail: detail.into() } }

#[cfg(unix)]
mod sys {
    use std::ffi::{c_int, c_void};
    pub(super) const SOL_SOCKET: c_int = if cfg!(target_os = "macos") { 0xffff } else { 1 };
    pub(super) const SCM_RIGHTS: c_int = 1;
    pub(super) const MSG_CMSG_CLOEXEC: c_int = if cfg!(target_os = "linux") { 0x4000_0000 } else { 0 };
    pub(super) const MSG_NOSIGNAL: c_int = if cfg!(target_os = "linux") { 0x4000 } else { 0 };
    pub(super) const MSG_CTRUNC: c_int = if cfg!(target_os = "macos") { 0x20 } else { 0x8 };
    pub(super) const F_GETFD: c_int = 1; pub(super) const F_SETFD: c_int = 2; pub(super) const FD_CLOEXEC: c_int = 1;
    pub(super) const SIGSEGV: c_int = 11; pub(super) const SIG_DFL: isize = 0; pub(super) const SIG_ERR: isize = -1;
    #[cfg(target_os = "macos")] pub(super) type CmsgLen = u32;
    #[cfg(not(target_os = "macos"))] pub(super) type CmsgLen = usize;
    #[cfg(target_os = "macos")] pub(super) type IovLen = c_int;
    #[cfg(not(target_os = "macos"))] pub(super) type IovLen = usize;
    #[repr(C)]
    pub(super) struct IoVec { pub(super) iov_base: *mut c_void, pub(super) iov_len: usize }
    #[repr(C)]
    pub(super) struct MsgHdr {
        pub(super) msg_name: *mut c_void, pub(super) msg_namelen: u32,
        pub(super) msg_iov: *mut IoVec, pub(super) msg_iovlen: IovLen,
        pub(super) msg_control: *mut c_void, pub(super) msg_controllen: CmsgLen, pub(super) msg_flags: c_int,
    }
    #[repr(C)] #[derive(Clone, Copy)]
    pub(super) struct CmsgHdr { pub(super) cmsg_len: CmsgLen, pub(super) cmsg_level: c_int, pub(super) cmsg_type: c_int }
    pub(super) const fn cmsg_align(len: usize) -> usize { let a = align_of::<CmsgHdr>(); (len + a - 1) & !(a - 1) }
    pub(super) const CMSG_BUF_LEN: usize = cmsg_align(size_of::<CmsgHdr>()) + cmsg_align(size_of::<[c_int; 8]>());
    pub(super) const CMSG_FD_OFF: usize = cmsg_align(size_of::<CmsgHdr>());
    pub(super) const CMSG_FD_LEN: usize = CMSG_FD_OFF + size_of::<c_int>();
    pub(super) const CMSG_FD_SPACE: usize = CMSG_FD_OFF + cmsg_align(size_of::<c_int>());
    #[cfg(target_os = "macos")] pub(super) const fn to_cmsg(n: usize) -> u32 { n as u32 }
    #[cfg(not(target_os = "macos"))] pub(super) const fn to_cmsg(n: usize) -> usize { n }
    pub(super) const CMSG_BUF_LEN_C: CmsgLen = to_cmsg(CMSG_BUF_LEN);
    #[cfg(target_os = "macos")] pub(super) const fn to_usize(n: u32) -> usize { n as usize }
    #[cfg(not(target_os = "macos"))] pub(super) const fn to_usize(n: usize) -> usize { n }
    #[repr(C)]
    pub(super) struct AlignedCmsgBuf { pub(super) _align: [CmsgHdr; 0], pub(super) bytes: [u8; CMSG_BUF_LEN] }
    unsafe extern "C" {
        pub(super) fn recvmsg(fd: c_int, msg: *mut MsgHdr, flags: c_int) -> isize;
        pub(super) fn sendmsg(fd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
        pub(super) fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int; pub(super) fn signal(sig: c_int, handler: isize) -> isize;
    }
}

#[cfg(unix)]
fn extract_scm_rights_fds(control: &[u8]) -> (Vec<OwnedFd>, bool) {
    let (mut fds, mut invalid_fd, mut offset) = (Vec::new(), false, 0usize);
    let (hdr_sz, data_off) = (size_of::<sys::CmsgHdr>(), sys::cmsg_align(size_of::<sys::CmsgHdr>()));
    while let Some(hdr_b) = offset.checked_add(hdr_sz).and_then(|end| control.get(offset..end)) {
        // SAFETY: `hdr_b.len() == size_of::<sys::CmsgHdr>()` and `read_unaligned` allows any alignment.
        let hdr = unsafe { std::ptr::read_unaligned(hdr_b.as_ptr().cast::<sys::CmsgHdr>()) };
        let cmsg_len = sys::to_usize(hdr.cmsg_len);
        let Some(cmsg_end) = offset.checked_add(cmsg_len) else { break };
        if cmsg_len < hdr_sz || cmsg_end > control.len() { break; }
        if hdr.cmsg_level == sys::SOL_SOCKET && hdr.cmsg_type == sys::SCM_RIGHTS
            && let Some(payload) = offset.checked_add(data_off).and_then(|s| control.get(s..cmsg_end))
        {
            for &raw_b in payload.as_chunks::<{ size_of::<RawFd>() }>().0 {
                let fd = RawFd::from_ne_bytes(raw_b);
                // SAFETY: Kernel transferred ownership of a fresh valid FD via SCM_RIGHTS.
                if fd >= 0 { fds.push(unsafe { OwnedFd::from_raw_fd(fd) }); } else { invalid_fd = true; }
            }
        }
        let step = sys::cmsg_align(cmsg_len);
        if step == 0 { break; }
        offset = offset.saturating_add(step);
    }
    (fds, invalid_fd)
}

fn read_request_payload(stream: &mut IpcStream, len_buf: [u8; 4]) -> Result<PdfSandboxIpcRequest, ServerError> {
    let frame_len = u32::from_be_bytes(len_buf) as usize;
    if frame_len == 0 || frame_len > MAX_IPC_FRAME_BYTES {
        return Err(sandbox_err(format!("IPC request frame length {frame_len} out of bounds")));
    }
    let mut payload = vec![0u8; frame_len];
    stream.read_exact(&mut payload).map_err(|err| sandbox_err(format!("IPC payload read failed: {err}")))?;
    serde_json::from_slice(&payload).map_err(|err| sandbox_err(format!("IPC request decode failed: {err}")))
}

#[cfg(unix)]
pub(crate) fn recv_request_with_fd(stream: &mut UnixStream) -> Result<Option<(PdfSandboxIpcRequest, File)>, ServerError> {
    static RESET_SEGV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !RESET_SEGV.swap(true, std::sync::atomic::Ordering::AcqRel) {
        // SAFETY: Restores default SIGSEGV termination in the isolated worker process.
        if unsafe { sys::signal(sys::SIGSEGV, sys::SIG_DFL) } == sys::SIG_ERR { return Err(sandbox_err(format!("signal(SIGSEGV) failed: {}", io::Error::last_os_error()))); }
    }
    let mut len_buf = [0u8; 4];
    let (received, cmsg_buf, control_len, msg_flags) = loop {
        let mut cmsg_buf = sys::AlignedCmsgBuf { _align: [], bytes: [0u8; sys::CMSG_BUF_LEN] };
        let mut iov = sys::IoVec { iov_base: len_buf.as_mut_ptr().cast(), iov_len: len_buf.len() };
        let mut msg = sys::MsgHdr {
            msg_name: std::ptr::null_mut(), msg_namelen: 0, msg_iov: &raw mut iov, msg_iovlen: 1,
            msg_control: cmsg_buf.bytes.as_mut_ptr().cast(), msg_controllen: sys::CMSG_BUF_LEN_C, msg_flags: 0,
        };
        // SAFETY: `stream` is an open UnixStream FD; `msg` references live stack buffers for the syscall.
        let rc = unsafe { sys::recvmsg(stream.as_raw_fd(), &raw mut msg, sys::MSG_CMSG_CLOEXEC) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted { continue; }
            return Err(sandbox_err(format!("recvmsg failed: {err}")));
        }
        let received = usize::try_from(rc).map_err(|err| sandbox_err(format!("invalid recvmsg len: {err}")))?;
        let ctrl_len = sys::to_usize(msg.msg_controllen).min(cmsg_buf.bytes.len());
        break (received, cmsg_buf, ctrl_len, msg.msg_flags);
    };
    let Some(control) = cmsg_buf.bytes.get(..control_len) else { return Err(sandbox_err("invalid cmsg length")); };
    let (fds, invalid_fd) = extract_scm_rights_fds(control);
    if invalid_fd || (msg_flags & sys::MSG_CTRUNC) != 0 { return Err(sandbox_err("truncated/invalid SCM_RIGHTS")); }
    if received == 0 { return if fds.is_empty() { Ok(None) } else { Err(sandbox_err("unexpected fd on IPC EOF")) }; }
    let [owned_fd] = <[OwnedFd; 1]>::try_from(fds)
        .map_err(|extra| sandbox_err(format!("expected 1 SCM_RIGHTS fd, got {}", extra.len())))?;
    let file = File::from(owned_fd);
    let Some(rest) = len_buf.get_mut(received..) else { return Err(sandbox_err("recvmsg overflowed header")); };
    if !rest.is_empty() { stream.read_exact(rest).map_err(|err| sandbox_err(format!("IPC len read failed: {err}")))?; }
    Ok(Some((read_request_payload(stream, len_buf)?, file)))
}

#[cfg(windows)]
pub(crate) fn recv_request_with_fd(stream: &mut File) -> Result<Option<(PdfSandboxIpcRequest, File)>, ServerError> {
    let mut hdr = [0u8; 12];
    let first = loop {
        match stream.read(&mut hdr) {
            Ok(0) => return Ok(None), Ok(n) => break n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(sandbox_err(format!("IPC pipe read failed: {err}"))),
        }
    };
    let Some(rest) = hdr.get_mut(first..) else { return Err(sandbox_err("IPC pipe header overflow")); };
    if !rest.is_empty() { stream.read_exact(rest).map_err(|err| sandbox_err(format!("IPC hdr read failed: {err}")))?; }
    let [h0, h1, h2, h3, h4, h5, h6, h7, l0, l1, l2, l3] = hdr;
    let hval = usize::try_from(u64::from_be_bytes([h0, h1, h2, h3, h4, h5, h6, h7]))
        .map_err(|err| sandbox_err(format!("invalid IPC handle: {err}")))?;
    if hval == 0 { return Err(sandbox_err("null duplicated container handle")); }
    // SAFETY: Supervisor transferred a valid duplicated read-only handle over the IPC pipe.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(hval as RawHandle) });
    Ok(Some((read_request_payload(stream, [l0, l1, l2, l3])?, file)))
}

pub(crate) fn send_response(stream: &mut IpcStream, resp: &PdfSandboxIpcResponse) -> Result<(), ServerError> {
    let payload = serde_json::to_vec(resp).map_err(|err| sandbox_err(format!("IPC encode failed: {err}")))?;
    if payload.len() > MAX_IPC_FRAME_BYTES { return Err(sandbox_err("IPC response frame exceeds limit")); }
    let len_u32 = u32::try_from(payload.len()).map_err(|err| sandbox_err(format!("IPC len overflow: {err}")))?;
    stream.write_all(&len_u32.to_be_bytes()).and_then(|()| stream.write_all(&payload))
        .and_then(|()| stream.flush()).map_err(|err| sandbox_err(format!("IPC response write failed: {err}")))
}

#[cfg(unix)]
pub(crate) fn clear_cloexec(fd: RawFd) -> Result<(), ServerError> {
    // SAFETY: `fcntl(F_GETFD/F_SETFD)` queries and clears `FD_CLOEXEC` on an open `fd` prior to worker spawn.
    let flags = unsafe { sys::fcntl(fd, sys::F_GETFD) };
    if flags < 0 { return Err(sandbox_err(format!("fcntl(F_GETFD) failed: {}", io::Error::last_os_error()))); }
    if unsafe { sys::fcntl(fd, sys::F_SETFD, flags & !sys::FD_CLOEXEC) } < 0 { return Err(sandbox_err(format!("fcntl(F_SETFD) failed: {}", io::Error::last_os_error()))); }
    Ok(())
}
#[cfg(unix)]
async fn write_all_async(stream: &tokio::net::UnixStream, mut buf: &[u8]) -> Result<(), ServerError> {
    while !buf.is_empty() {
        stream.writable().await.map_err(|err| sandbox_err(format!("IPC writable failed: {err}")))?;
        match stream.try_write(buf) {
            Ok(0) => return Err(sandbox_err("IPC peer closed during request write")),
            Ok(n) => buf = buf.get(n..).ok_or_else(|| sandbox_err("IPC write slice overflow"))?,
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(err) => return Err(sandbox_err(format!("IPC request write failed: {err}"))),
        }
    }
    Ok(())
}
#[cfg(unix)]
async fn read_exact_async(stream: &tokio::net::UnixStream, mut buf: &mut [u8]) -> Result<(), ServerError> {
    while !buf.is_empty() {
        stream.readable().await.map_err(|err| sandbox_err(format!("IPC readable failed: {err}")))?;
        match stream.try_read(buf) {
            Ok(0) => return Err(sandbox_err("IPC worker closed connection prematurely")),
            Ok(n) => buf = buf.get_mut(n..).ok_or_else(|| sandbox_err("IPC read slice overflow"))?,
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(err) => return Err(sandbox_err(format!("IPC response read failed: {err}"))),
        }
    }
    Ok(())
}
#[cfg(unix)]
pub(crate) async fn send_request_with_fd(stream: &tokio::net::UnixStream, req: &PdfSandboxIpcRequest, readonly_fd: RawFd) -> Result<(), ServerError> {
    if readonly_fd < 0 { return Err(sandbox_err(format!("negative readonly fd: {readonly_fd}"))); }
    let payload = serde_json::to_vec(req).map_err(|err| sandbox_err(format!("IPC request encode failed: {err}")))?;
    if payload.is_empty() || payload.len() > MAX_IPC_FRAME_BYTES { return Err(sandbox_err(format!("IPC request len {} out of bounds", payload.len()))); }
    let mut len_bytes = u32::try_from(payload.len()).map_err(|err| sandbox_err(format!("IPC len overflow: {err}")))?.to_be_bytes();
    let mut cmsg_buf = sys::AlignedCmsgBuf { _align: [], bytes: [0u8; sys::CMSG_BUF_LEN] };
    let hdr = sys::CmsgHdr { cmsg_len: sys::to_cmsg(sys::CMSG_FD_LEN), cmsg_level: sys::SOL_SOCKET, cmsg_type: sys::SCM_RIGHTS };
    let hdr_slot = cmsg_buf.bytes.get_mut(..size_of::<sys::CmsgHdr>()).ok_or_else(|| sandbox_err("cmsg hdr overflow"))?;
    // SAFETY: `hdr_slot` has length `size_of::<sys::CmsgHdr>()` and `write_unaligned` allows any alignment.
    unsafe { std::ptr::write_unaligned(hdr_slot.as_mut_ptr().cast::<sys::CmsgHdr>(), hdr) };
    cmsg_buf.bytes.get_mut(sys::CMSG_FD_OFF..sys::CMSG_FD_LEN).ok_or_else(|| sandbox_err("cmsg fd overflow"))?.copy_from_slice(&readonly_fd.to_ne_bytes());
    let sent = loop {
        stream.writable().await.map_err(|err| sandbox_err(format!("IPC writable failed: {err}")))?;
        match stream.try_io(tokio::io::Interest::WRITABLE, || {
            let mut iov = sys::IoVec { iov_base: len_bytes.as_mut_ptr().cast(), iov_len: len_bytes.len() };
            let msg = sys::MsgHdr { msg_name: std::ptr::null_mut(), msg_namelen: 0, msg_iov: &raw mut iov, msg_iovlen: 1, msg_control: cmsg_buf.bytes.as_mut_ptr().cast(), msg_controllen: sys::to_cmsg(sys::CMSG_FD_SPACE), msg_flags: 0 };
            // SAFETY: `stream` is an open UnixStream FD; `msg` references live stack buffers for the syscall.
            let rc = unsafe { sys::sendmsg(stream.as_raw_fd(), &raw const msg, sys::MSG_NOSIGNAL) };
            if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(rc) }
        }) {
            Ok(0) => return Err(sandbox_err("sendmsg returned 0 bytes")),
            Ok(rc) => break usize::try_from(rc).map_err(|err| sandbox_err(format!("invalid sendmsg len: {err}")))?,
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(err) => return Err(sandbox_err(format!("sendmsg failed: {err}"))),
        }
    };
    let rem_len = len_bytes.get(sent..).ok_or_else(|| sandbox_err("sendmsg length overflow"))?;
    if !rem_len.is_empty() { write_all_async(stream, rem_len).await?; }
    write_all_async(stream, &payload).await
}
#[cfg(unix)]
pub(crate) async fn recv_response(stream: &tokio::net::UnixStream) -> Result<PdfSandboxIpcResponse, ServerError> {
    let mut len_buf = [0u8; 4];
    read_exact_async(stream, &mut len_buf).await?;
    let frame_len = u32::from_be_bytes(len_buf) as usize;
    if frame_len == 0 || frame_len > MAX_IPC_FRAME_BYTES { return Err(sandbox_err(format!("IPC response len {frame_len} out of bounds"))); }
    let mut payload = vec![0u8; frame_len];
    read_exact_async(stream, &mut payload).await?;
    serde_json::from_slice(&payload).map_err(|err| sandbox_err(format!("IPC response decode failed: {err}")))
}
