# Networking

`std.net` provides synchronous Linux IPv4 TCP listeners and streams, UDP
sockets, and timeout-based readiness checks.
Addresses are host-order `u32` values. `any_ipv4` and `loopback_ipv4` cover the
common bind and local-connect cases. Ports are host-order `u16` values.

`TcpStream` implements the public `read` and `write` shapes used by `std.io`.
Reads and writes can complete short. Listener, stream, and connect operations
receive an explicit `Io`, honor cancellation before entering the system call,
and return `std.io.Error`. Callers close each successfully created handle.

Use `std.net.bind_udp` to create a UDP socket. `send_to` sends one datagram and
`receive_from` returns its byte count and source address. `wait_readable` and
`wait_writable` use an explicit millisecond timeout. `false` means that the
timeout elapsed without readiness.

`set_nonblocking` changes a listener, stream, or UDP socket explicitly. It
preserves the existing descriptor flags and changes only `O_NONBLOCK`.

TLS stays external.

`std.dns.resolve_ipv4` receives `Io`, resolves a null-terminated hostname through
the platform resolver, and returns one host-order IPv4 address. Resolver failures remain
distinct from socket I/O errors through `std.dns.Error`.
