# Networking

`std.net` provides synchronous IPv4 TCP listeners and streams, UDP sockets, and
timeout-based readiness checks on every target in the
[platform support matrix](../README.md#platform-support).
Addresses are host-order `u32` values. `any_ipv4` and `loopback_ipv4` cover the
common bind and local-connect cases. Ports are host-order `u16` values.

`TcpStream` implements the public `read` and `write` shapes used by `std.io`.
Reads and writes can complete short. Listener, stream, and connect operations
receive an explicit `Io`, honor cancellation before entering the system call,
and return `std.io.Error`. Callers close each successfully created handle.
The platform stream boundary accepts byte slices and returns typed byte counts;
raw pointers, lengths, flags, and Linux errno values remain in syscall veneers.

Use `std.net.bind_udp` to create a UDP socket. `send_to` sends one datagram and
`receive_from` returns its byte count and source address. `wait_readable` and
`wait_writable` use an explicit millisecond timeout. `false` means that the
timeout elapsed without readiness.
The platform datagram boundary also accepts slices. It returns source addresses
and ports in host order without exposing kernel `sockaddr` layouts or mutable
length outputs.

`set_nonblocking` changes a listener, stream, or UDP socket explicitly. It
preserves the existing descriptor flags and changes only `O_NONBLOCK`.

Socket control uses `std.platform.net` typed operations. `socket(kind)` accepts
`SocketKind.stream{}` or `SocketKind.datagram{}` and returns `Error!i32`.
`bind(fd, endpoint)` and `connect(fd, endpoint)` accept an IPv4 `Endpoint`
with host-order `address: u32` and `port: u16` fields. `local_address(fd)`
returns that same type after checking the kernel address length and family.
`accept(fd)` returns a descriptor without exposing kernel address storage.

`listen(fd, backlog)` accepts `u32` backlogs up to 2147483647. The higher-level
`listen_tcp` rejects negative backlogs. `set_nonblocking(fd, enabled)` and
`close(fd)` return `Error!void`. Socket handles invalidate their descriptor
when close is attempted; callers must not retry close after a failure.
Failed bind, listen, and connect operations release newly created descriptors.

IO errors distinguish `address_in_use`, `connection_refused`, `connection_reset`,
and `in_progress`. Socket sends use Linux
[`MSG_NOSIGNAL`](https://github.com/torvalds/linux/blob/master/include/linux/socket.h)
so broken-pipe errors return to the caller without delivering SIGPIPE.
The executable `e2e/cases/stdlib/_support/net_typed_control_shared.ysa` example covers
socket setup, nonblocking accept, failure cleanup, and typed errors in hosted
and kernel-direct builds.

TLS stays external.

`std.dns.resolve_ipv4` receives `Io` and a length-bearing hostname, then returns
one host-order IPv4 address through a typed platform resolver. Empty names,
embedded NUL bytes, empty non-root labels, labels longer than 63 bytes, and
names longer than 253 bytes return `invalid_argument` before file or socket
access. A single trailing dot represents the DNS root label and is accepted. Resolver
queries use kernel-generated transaction IDs, a UDP socket connected to the
configured nameserver, and response transaction/question validation. Resolver
failures remain distinct from socket I/O errors through `std.dns.Error`.
