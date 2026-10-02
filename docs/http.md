# HTTP/1.1 Foundation

`std.http.request.parse` parses a complete HTTP/1.1 request head from a
caller-owned byte slice. It returns borrowed method, target, and header views.
The input must remain alive while these views are in use. `Request.headers`
iterates headers in source order without allocation.

`std.http.response.append` writes a status line, content length, content type,
connection-close header, and body into a caller-owned `std.buffer.Buffer`.
The allocator follows the output-buffer argument: `append(out, alloc, status,
reason, content_type, body)`. The result reports invalid status, allocation
failure, or size overflow. Allocation failure can leave a partial response in
the buffer; the caller must handle the error before sending it.

The foundation intentionally does not implement TLS, HTTP/2, implicit socket
ownership, hidden buffering, or background work. The executable conformance
example is `e2e/cases/stdlib/http_foundation.ysa`.
