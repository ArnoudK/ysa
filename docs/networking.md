# Networking

`std.net` provides synchronous Linux IPv4 TCP listeners and streams, UDP
sockets, and timeout-based readiness checks.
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

TLS stays external.

`std.dns.resolve_ipv4` receives `Io` and a length-bearing hostname, then returns
one host-order IPv4 address through a typed platform resolver. Empty names,
embedded NUL bytes, empty non-root labels, labels longer than 63 bytes, and
names longer than 253 bytes return `invalid_argument` before file or socket
access. A single trailing dot represents the DNS root label and is accepted. Resolver
failures remain distinct from socket I/O errors through `std.dns.Error`.
