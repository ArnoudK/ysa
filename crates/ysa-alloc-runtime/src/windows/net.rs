//! Winsock sockets retain their full native handle behind a standard-library descriptor.

use super::{Arc, HashMap, Mutex, OnceLock, error, lock, number, status, text};
use std::{
    net::ToSocketAddrs,
    os::windows::io::{AsRawSocket, FromRawSocket, OwnedSocket},
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, FIONBIO, INVALID_SOCKET, POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT, POLLPRI,
    POLLRDNORM, POLLWRNORM, SOCK_DGRAM, SOCK_STREAM, SOCKET, SOCKET_ERROR, WSADATA,
    WSAGetLastError, WSAPOLLFD, WSAPoll, WSAStartup, accept, bind, connect, getsockname,
    ioctlsocket, listen, recvfrom, sendto, socket,
};

fn sockets() -> &'static Mutex<HashMap<i32, Arc<OwnedSocket>>> {
    static SOCKETS: OnceLock<Mutex<HashMap<i32, Arc<OwnedSocket>>>> = OnceLock::new();
    SOCKETS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn initialize() -> Result<(), i32> {
    static INITIALIZED: OnceLock<i32> = OnceLock::new();
    let code = *INITIALIZED.get_or_init(|| {
        let mut data = WSADATA::default();
        // SAFETY: data is writable WSADATA storage; Winsock stays initialized for process lifetime.
        unsafe { WSAStartup(0x202, &raw mut data) }
    });
    if code == 0 {
        Ok(())
    } else {
        Err(error(std::io::Error::from_raw_os_error(code)))
    }
}
fn socket_error() -> i32 {
    // SAFETY: reads the calling thread's Winsock error.
    error(std::io::Error::from_raw_os_error(unsafe {
        WSAGetLastError()
    }))
}
fn socket_status(code: i32) -> Result<i32, i32> {
    if code == SOCKET_ERROR {
        Err(socket_error())
    } else {
        Ok(code)
    }
}
fn get(id: i32) -> Result<Arc<OwnedSocket>, i32> {
    lock(sockets()).get(&id).map(Arc::clone).ok_or(-9)
}
fn insert(raw: SOCKET) -> Result<i32, i32> {
    if raw == INVALID_SOCKET {
        return Err(socket_error());
    }
    // SAFETY: a successful socket/accept transfers exclusive socket ownership.
    let socket = unsafe { OwnedSocket::from_raw_socket(raw as u64) };
    let id = super::next_descriptor()?;
    lock(sockets()).insert(id, Arc::new(socket));
    Ok(id)
}
#[repr(C)]
struct SocketAddress {
    family: u16,
    port: u16,
    address: u32,
    zero: [u8; 8],
}
fn address(ip: u32, port: u16) -> SocketAddress {
    SocketAddress {
        family: AF_INET,
        port: port.to_be(),
        address: ip.to_be(),
        zero: [0; 8],
    }
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket(kind: i32) -> i32 {
    number((|| {
        initialize()?;
        if !matches!(kind, SOCK_STREAM | SOCK_DGRAM) {
            return Err(-22);
        }
        // SAFETY: validated IPv4 socket parameters.
        insert(unsafe { socket(i32::from(AF_INET), kind, 0) })
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_address(id: i32, ip: u32, port: u16, connecting: i32) -> i32 {
    status((|| {
        let socket = get(id)?;
        let address = address(ip, port);
        // SAFETY: address is the 16-byte IPv4 ABI layout, socket remains live for the call.
        let result = unsafe {
            if connecting != 0 {
                connect(raw_socket(&socket), (&raw const address).cast(), 16)
            } else {
                bind(raw_socket(&socket), (&raw const address).cast(), 16)
            }
        };
        match socket_status(result) {
            Err(-11) if connecting != 0 => Err(-115),
            result => result.map(|_| ()),
        }
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_listen(id: i32, backlog: u32) -> i32 {
    status((|| {
        let socket = get(id)?;
        let backlog = i32::try_from(backlog).map_err(|_| -22)?;
        // SAFETY: the socket remains live during the call.
        socket_status(unsafe { listen(raw_socket(&socket), backlog) }).map(|_| ())
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_accept(id: i32) -> i32 {
    number((|| {
        let socket = get(id)?;
        // SAFETY: socket remains live; null address outputs are permitted by Winsock.
        insert(unsafe {
            accept(
                raw_socket(&socket),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        })
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_local(id: i32, ip: *mut u32, port: *mut u16) -> i32 {
    status((|| {
        if ip.is_null() || port.is_null() {
            return Err(-22);
        }
        let socket = get(id)?;
        let mut address = address(0, 0);
        let mut size = 16;
        // SAFETY: socket and all output pointers are live with the documented sizes.
        unsafe {
            socket_status(getsockname(
                raw_socket(&socket),
                (&raw mut address).cast(),
                &raw mut size,
            ))?;
            if size != 16 || address.family != AF_INET {
                return Err(-5);
            }
            ip.write(u32::from_be(address.address));
            port.write(u16::from_be(address.port));
        }
        Ok(())
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_nonblocking(id: i32, enabled: u32) -> i32 {
    status((|| {
        let socket = get(id)?;
        let mut enabled = enabled;
        // SAFETY: socket is live and the ioctl argument is a writable u32.
        socket_status(unsafe { ioctlsocket(raw_socket(&socket), FIONBIO, &raw mut enabled) })
            .map(|_| ())
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_close(id: i32) -> i32 {
    status(lock(sockets()).remove(&id).ok_or(-9).map(|_| ()))
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_send(
    id: i32,
    pointer: *const u8,
    length: usize,
    ip: u32,
    port: u16,
    datagram: i32,
) -> i64 {
    let result = (|| {
        let socket = get(id)?;
        let length = i32::try_from(length).map_err(|_| -22)?;
        let destination = address(ip, port);
        let (address, size) = if datagram != 0 {
            ((&raw const destination).cast(), 16)
        } else {
            (std::ptr::null(), 0)
        };
        // SAFETY: std.net supplies readable bytes; the destination and socket remain live.
        socket_status(unsafe { sendto(raw_socket(&socket), pointer, length, 0, address, size) })
    })();
    i64::from(number(result))
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_recv(
    id: i32,
    pointer: *mut u8,
    length: usize,
    ip: *mut u32,
    port: *mut u16,
) -> i64 {
    let result = (|| {
        let socket = get(id)?;
        let length = i32::try_from(length).map_err(|_| -22)?;
        let mut source = address(0, 0);
        let mut size = 16;
        // SAFETY: std.net supplies writable bytes; address output storage and socket are live.
        let count = unsafe {
            recvfrom(
                raw_socket(&socket),
                pointer,
                length,
                0,
                (&raw mut source).cast(),
                &raw mut size,
            )
        };
        let count = socket_status(count)?;
        if !ip.is_null() && !port.is_null() {
            if size != 16 || source.family != AF_INET {
                return Err(-5);
            }
            // SAFETY: non-null optional output pointers belong to the caller.
            unsafe {
                ip.write(u32::from_be(source.address));
                port.write(u16::from_be(source.port));
            }
        }
        Ok(count)
    })();
    i64::from(number(result))
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    returned_events: i16,
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_poll(pointer: *mut PollFd, count: usize, timeout: i32) -> i64 {
    i64::from(number((|| {
        initialize()?;
        if count > i32::MAX as usize || (count != 0 && pointer.is_null()) {
            return Err(-22);
        }
        if count == 0 {
            wait_without_sockets(timeout);
            return Ok(0);
        }
        // SAFETY: std.event supplies count writable PollFd records.
        let events = unsafe { std::slice::from_raw_parts_mut(pointer, count) };
        let mut owners = Vec::new();
        let mut invalid = 0;
        for (index, event) in events.iter_mut().enumerate() {
            event.returned_events = 0;
            if event.fd < 0 {
                continue;
            }
            if let Ok(socket) = get(event.fd) {
                owners.push((index, socket));
            } else {
                event.returned_events = 32;
                invalid += 1;
            }
        }
        let timeout = if invalid > 0 { 0 } else { timeout.max(-1) };
        if owners.is_empty() {
            wait_without_sockets(timeout);
            return Ok(invalid);
        }
        let mut native = owners
            .iter()
            .map(|(index, socket)| WSAPOLLFD {
                fd: raw_socket(socket),
                events: to_poll_flags(events[*index].events),
                revents: 0,
            })
            .collect::<Vec<_>>();
        // SAFETY: native holds writable WSAPOLLFD records and owners keep sockets alive.
        let ready = socket_status(unsafe {
            WSAPoll(
                native.as_mut_ptr(),
                u32::try_from(native.len()).map_err(|_| -22)?,
                timeout,
            )
        })?;
        for ((index, _), native) in owners.iter().zip(native) {
            events[*index].returned_events = from_poll_flags(native.revents);
        }
        Ok(ready + invalid)
    })()))
}
fn wait_without_sockets(timeout: i32) {
    if let Ok(milliseconds) = u64::try_from(timeout) {
        std::thread::sleep(std::time::Duration::from_millis(milliseconds));
    } else {
        // No descriptor can wake this wait; tolerate spurious unparks.
        loop {
            std::thread::park();
        }
    }
}
fn to_poll_flags(flags: i16) -> i16 {
    (if flags & 1 != 0 { POLLRDNORM } else { 0 })
        | (if flags & 2 != 0 { POLLPRI } else { 0 })
        | (if flags & 4 != 0 { POLLWRNORM } else { 0 })
}
fn from_poll_flags(flags: i16) -> i16 {
    let mut result = 0;
    for (native, standard) in [
        (POLLIN, 1),
        (POLLPRI, 2),
        (POLLOUT, 4),
        (POLLERR, 8),
        (POLLHUP, 16),
        (POLLNVAL, 32),
    ] {
        if flags & native != 0 {
            result |= standard;
        }
    }
    result
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_dns(pointer: *const u8, length: usize, output: *mut u32) -> i32 {
    status((|| {
        if output.is_null() {
            return Err(-22);
        }
        let name = text(pointer, length)?;
        if name.is_empty() {
            return Err(-22);
        }
        let mut addresses = (name.as_str(), 0).to_socket_addrs().map_err(error)?;
        let ip = addresses
            .find_map(|address| match address.ip() {
                std::net::IpAddr::V4(ip) => Some(u32::from(ip)),
                std::net::IpAddr::V6(_) => None,
            })
            .ok_or(-2)?;
        // SAFETY: std.dns supplies writable IPv4 output storage.
        unsafe {
            output.write(ip);
        }
        Ok(())
    })())
}

fn raw_socket(socket: &OwnedSocket) -> usize {
    usize::try_from(socket.as_raw_socket())
        .unwrap_or_else(|_| panic!("socket handle does not fit target"))
}

fn boolean_option(option: i32) -> Result<(i32, i32), i32> {
    use windows_sys::Win32::Networking::WinSock::{
        IPPROTO_TCP, SO_BROADCAST, SO_KEEPALIVE, SOL_SOCKET, TCP_NODELAY,
    };
    match option {
        0 => Ok((IPPROTO_TCP, TCP_NODELAY)),
        1 => Ok((SOL_SOCKET, SO_KEEPALIVE)),
        2 => Ok((SOL_SOCKET, SO_BROADCAST)),
        _ => Err(-22),
    }
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_shutdown(id: i32, how: i32) -> i32 {
    status((|| {
        if !(0..=2).contains(&how) {
            return Err(-22);
        }
        let socket = get(id)?;
        // SAFETY: socket remains live and how is a validated shutdown direction.
        socket_status(unsafe {
            windows_sys::Win32::Networking::WinSock::shutdown(raw_socket(&socket), how)
        })
        .map(|_| ())
    })())
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_set_option(id: i32, option: i32, value: i32) -> i32 {
    status((|| {
        if !matches!(value, 0 | 1) {
            return Err(-22);
        }
        let (level, name) = boolean_option(option)?;
        let socket = get(id)?;
        // SAFETY: socket remains live; value has the four-byte BOOL/int option layout.
        socket_status(unsafe {
            windows_sys::Win32::Networking::WinSock::setsockopt(
                raw_socket(&socket),
                level,
                name,
                (&raw const value).cast(),
                4,
            )
        })
        .map(|_| ())
    })())
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_socket_get_option(id: i32, option: i32, value: *mut i32) -> i32 {
    status((|| {
        if value.is_null() {
            return Err(-22);
        }
        let (level, name) = boolean_option(option)?;
        let socket = get(id)?;
        let mut size = 4;
        let mut bytes = [0u8; 4];
        // SAFETY: the caller supplies a writable four-byte option value.
        socket_status(unsafe {
            windows_sys::Win32::Networking::WinSock::getsockopt(
                raw_socket(&socket),
                level,
                name,
                bytes.as_mut_ptr(),
                &raw mut size,
            )
        })?;
        let size = usize::try_from(size).map_err(|_| -5)?;
        if size == 0 || size > bytes.len() {
            return Err(-5);
        }
        // Winsock reports the number of initialized bytes. Wine returns a
        // one-byte TCP_NODELAY value; decode the returned boolean bytes directly.
        let enabled = i32::from(bytes[..size].iter().any(|byte| *byte != 0));
        // SAFETY: the caller supplies writable i32 result storage.
        unsafe {
            value.write(enabled);
        }
        Ok(())
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_preserves_indices_and_counts_invalid_and_ready_descriptors() {
        let socket = ysa_windows_socket(SOCK_DGRAM);
        assert!(socket >= 0);
        assert_eq!(ysa_windows_socket_address(socket, 0x7f00_0001, 0, 0), 0);
        let closed = ysa_windows_socket(SOCK_DGRAM);
        assert!(closed >= 0);
        assert_eq!(ysa_windows_socket_close(closed), 0);
        let mut events = [
            PollFd {
                fd: -1,
                events: 1,
                returned_events: 99,
            },
            PollFd {
                fd: closed,
                events: 1,
                returned_events: 99,
            },
            PollFd {
                fd: socket,
                events: 4,
                returned_events: 99,
            },
            PollFd {
                fd: socket,
                events: 1,
                returned_events: 99,
            },
        ];
        // Invalid descriptors must prevent even an indefinite timeout from blocking.
        assert_eq!(ysa_windows_poll(events.as_mut_ptr(), events.len(), -2), 2);
        assert_eq!(events[0].returned_events, 0);
        assert_eq!(events[1].returned_events, 32);
        assert_eq!(events[2].returned_events & 4, 4);
        assert_eq!(events[3].returned_events, 0);
        assert_eq!(ysa_windows_socket_close(socket), 0);
        assert_eq!(ysa_windows_poll(events.as_mut_ptr(), events.len(), -1), 3);
    }

    #[test]
    fn poll_without_sockets_clears_events_and_waits_for_timeout() {
        assert_eq!(ysa_windows_poll(std::ptr::null_mut(), 0, 0), 0);
        let mut ignored = PollFd {
            fd: -2,
            events: 1,
            returned_events: 99,
        };
        let start = std::time::Instant::now();
        assert_eq!(ysa_windows_poll(&raw mut ignored, 1, 10), 0);
        assert!(start.elapsed() >= std::time::Duration::from_millis(10));
        assert_eq!(ignored.returned_events, 0);
        assert_eq!(ysa_windows_poll(std::ptr::null_mut(), 1, 0), -22);
    }
}
