//! Framing on the holder's sockets, and passing PTY masters between holders.
use super::*;

/// One frame, header and payload in a single vectored write: no copy of the payload (terminal
/// output is up to 64 KiB per frame) and, usually, one syscall.
pub(super) fn write_frame(w: &mut impl Write, tag: u8, id: u32, payload: &[u8]) -> io::Result<()> {
    let mut h = [0u8; 9];
    h[0] = tag;
    h[1..5].copy_from_slice(&id.to_le_bytes());
    h[5..9].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    let mut bufs = [io::IoSlice::new(&h), io::IoSlice::new(payload)];
    let mut bufs = &mut bufs[..];
    while !bufs.is_empty() {
        match w.write_vectored(bufs) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => io::IoSlice::advance_slices(&mut bufs, n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub(super) fn read_frame(r: &mut impl Read) -> io::Result<(u8, u32, Vec<u8>)> {
    let mut h = [0u8; 9];
    r.read_exact(&mut h)?;
    let id = u32::from_le_bytes(h[1..5].try_into().unwrap());
    let len = u32::from_le_bytes(h[5..9].try_into().unwrap()) as usize;
    let mut p = vec![0u8; len];
    r.read_exact(&mut p)?;
    Ok((h[0], id, p))
}

/// File descriptors passed per message (one data byte each), well under the kernel's limit.
const FDS_PER_MSG: usize = 32;

/// Pass `fds` over the socket (`SCM_RIGHTS`), in order. The receiver gets its own copies.
pub(super) fn send_fds(s: &UnixStream, fds: &[RawFd]) -> io::Result<()> {
    for chunk in fds.chunks(FDS_PER_MSG) {
        let bytes = std::mem::size_of_val(chunk) as u32;
        let mut cbuf = vec![0u8; unsafe { libc::CMSG_SPACE(bytes) } as usize];
        let mut byte = [0u8; 1];
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = cbuf.len() as _;
        unsafe {
            let c = libc::CMSG_FIRSTHDR(&raw const msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(bytes) as _;
            std::ptr::copy_nonoverlapping(chunk.as_ptr(), libc::CMSG_DATA(c).cast::<RawFd>(), chunk.len());
        }
        loop {
            if unsafe { libc::sendmsg(s.as_raw_fd(), &raw const msg, 0) } == 1 {
                break;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Receive `n` file descriptors sent by `send_fds`, each close-on-exec.
pub(super) fn recv_fds(s: &UnixStream, n: usize) -> io::Result<Vec<File>> {
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let bytes = (FDS_PER_MSG * std::mem::size_of::<RawFd>()) as u32;
        let mut cbuf = vec![0u8; unsafe { libc::CMSG_SPACE(bytes) } as usize];
        let mut byte = [0u8; 1];
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = cbuf.len() as _;
        let r = unsafe { libc::recvmsg(s.as_raw_fd(), &raw mut msg, 0) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let before = out.len();
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&raw const msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(c) as *const RawFd;
                    let k = ((*c).cmsg_len as usize - (data as usize - c as usize)) / std::mem::size_of::<RawFd>();
                    for i in 0..k {
                        let fd = std::ptr::read_unaligned(data.add(i));
                        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                        out.push(File::from_raw_fd(fd));
                    }
                }
                c = libc::CMSG_NXTHDR(&raw const msg, c);
            }
        }
        if out.len() == before || msg.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(io::Error::other("file descriptors lost in transit"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{read_frame, write_frame};
    use std::io::{self, Write};

    /// Takes at most 5 bytes per write (vectored or not), like a full socket buffer would.
    struct Trickle(Vec<u8>);
    impl Write for Trickle {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let n = b.len().min(5);
            self.0.extend_from_slice(&b[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn frames_roundtrip_through_partial_writes() {
        let mut w = Trickle(vec![]);
        let big: Vec<u8> = (0..70_000u32).map(|i| i as u8).collect();
        write_frame(&mut w, 103, 7, &big).unwrap();
        write_frame(&mut w, 104, 9, &[]).unwrap();
        let mut r = &w.0[..];
        assert_eq!(read_frame(&mut r).unwrap(), (103, 7, big));
        assert_eq!(read_frame(&mut r).unwrap(), (104, 9, vec![]));
        assert!(r.is_empty());
    }
}
