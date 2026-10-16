use super::helpers::*;

#[test]
fn builds_and_runs_imported_std_io_buffer_reader() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffer-reader-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [3]u8 = @splat([3]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 3)
                    dst_storage : mut [2]u8 = @splat([2]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 2)
                    src[0] = 4
                    src[1] = 5
                    src[2] = 9
                    io_value :: std.io.sync()
                    reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(src)
                    copied := reader.read(io_value, dst) catch |err| {
                        return 1
                    }
                    match copied == 2 {
                        true => {
                            return dst[0] + dst[1]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_buffer_writer() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffer-writer-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [3]u8 = @splat([3]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 3)
                    dst_storage : mut [2]u8 = @splat([2]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 2)
                    src[0] = 6
                    src[1] = 7
                    src[2] = 9
                    io_value :: std.io.sync()
                    writer : mut std.io.buffers.BufferWriter = std.io.buffer_writer(dst)
                    copied := writer.write(io_value, src) catch |err| {
                        return 1
                    }
                    match copied == 2 {
                        true => {
                            return dst[0] + dst[1]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(13));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_buffered_reader_adapter() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffered-reader-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [4]u8 = @splat([4]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 4)
                    scratch_storage : mut [2]u8 = @splat([2]u8, 0)
                    scratch :: @sliceFromPtr(@ptrCast([*]mut u8, ^scratch_storage[0]), 2)
                    dst_storage : mut [4]u8 = @splat([4]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 4)
                    src[0] = 2
                    src[1] = 3
                    src[2] = 5
                    src[3] = 7
                    io_value :: std.io.sync()
                    base : mut std.io.buffers.BufferReader = std.io.buffer_reader(src)
                    buffered : mut std.io.buffers.BufferedReader(std.io.buffers.BufferReader) = std.io.buffers.BufferedReader(std.io.buffers.BufferReader).{
                        reader: ^base,
                        buffer: scratch,
                        cursor: 0,
                        end: 0,
                    }
                    copied : u64 = buffered.read(io_value, dst) catch |err| {
                        return 1
                    }
                    more : u64 = buffered.read(io_value, dst[copied..]) catch |err| {
                        return 3
                    }
                    match copied + more == 4 {
                        true => {}
                        false => {
                            return 2
                        }
                    }
                    return dst[0] + dst[1] + dst[2] + dst[3]
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(17));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_buffered_writer_adapter() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffered-writer-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [5]u8 = @splat([5]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 5)
                    scratch_storage : mut [2]u8 = @splat([2]u8, 0)
                    scratch :: @sliceFromPtr(@ptrCast([*]mut u8, ^scratch_storage[0]), 2)
                    dst_storage : mut [5]u8 = @splat([5]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 5)
                    src[0] = 1
                    src[1] = 2
                    src[2] = 3
                    src[3] = 4
                    src[4] = 5
                    io_value :: std.io.sync()
                    base : mut std.io.buffers.BufferWriter = std.io.buffer_writer(dst)
                    buffered : mut std.io.buffers.BufferedWriter(std.io.buffers.BufferWriter) = std.io.buffers.BufferedWriter(std.io.buffers.BufferWriter).{
                        writer: ^base,
                        buffer: scratch,
                        cursor: 0,
                    }
                    copied : u64 = buffered.write(io_value, src) catch |err| {
                        return 1
                    }
                    match copied == 5 {
                        true => {}
                        false => {
                            return 3
                        }
                    }
                    buffered.flush(io_value) catch |err| {
                        return 2
                    }
                    return dst[0] + dst[1] + dst[2] + dst[3] + dst[4]
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(15));
    assert!(output.stdout.is_empty());
}

#[test]
fn buffered_writer_preserves_short_writes() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffered-short-write-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                ShortWriter :: struct {
                    bytes : []mut u8,
                    cursor : u64,

                    write :: proc(self: ^mut ShortWriter, io: std.io.Io, bytes: []u8) std.io.Error!u64 {
                        try std.io.check_canceled(io)
                        match bytes.len == 0 {
                            true => { return 0 }
                            false => {}
                        }
                        self^.bytes[self^.cursor] = bytes[0]
                        self^.cursor = self^.cursor + 1
                        return 1
                    }
                }

                main :: proc() u8 {
                    src_storage : mut [5]u8 = @splat([5]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 5)
                    scratch_storage : mut [2]u8 = @splat([2]u8, 0)
                    scratch :: @sliceFromPtr(@ptrCast([*]mut u8, ^scratch_storage[0]), 2)
                    dst_storage : mut [5]u8 = @splat([5]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 5)
                    src[0] = 1
                    src[1] = 2
                    src[2] = 3
                    src[3] = 4
                    src[4] = 5
                    io_value :: std.io.sync()
                    base : mut ShortWriter = ShortWriter.{bytes: dst, cursor: 0}
                    buffered : mut std.io.buffers.BufferedWriter(ShortWriter) = std.io.buffers.BufferedWriter(ShortWriter).{
                        writer: ^base,
                        buffer: scratch,
                        cursor: 0,
                    }
                    _ = buffered.write(io_value, src) catch |err| {
                        return 1
                    }
                    buffered.flush(io_value) catch |err| {
                        return 2
                    }
                    match base.cursor == 5 {
                        true => { return dst[0] + dst[1] + dst[2] + dst[3] + dst[4] }
                        false => { return 3 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(15));
    assert!(output.stdout.is_empty());
}

#[test]
fn io_helpers_reject_invalid_protocol_progress() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-invalid-progress-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                BadReader :: struct {
                    read :: proc(self: ^mut BadReader, io: std.io.Io, out: []mut u8) std.io.Error!u64 {
                        try std.io.check_canceled(io)
                        return out.len + 1
                    }
                }

                rejects_bad_count :: proc(io: std.io.Io, reader: ^mut BadReader, out: []mut u8) bool {
                    std.io.transfers.read_exact(BadReader, io, reader, out) catch |err| {
                        match err {
                            .unexpected => { return true }
                            _ => { return false }
                        }
                    }
                    return false
                }

                rejects_empty_scratch :: proc(io: std.io.Io, reader: ^mut BadReader, scratch: []mut u8) bool {
                    _ = std.io.transfers.discard(BadReader, io, reader, scratch) catch |err| {
                        match err {
                            .invalid_argument => { return true }
                            _ => { return false }
                        }
                    }
                    return false
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    reader : mut BadReader = BadReader.{}
                    out_storage : mut [1]u8 = @splat([1]u8, 0)
                    out :: @sliceFromPtr(@ptrCast([*]mut u8, ^out_storage[0]), 1)
                    match rejects_bad_count(io_value, ^reader, out) {
                        true => {}
                        false => { return 1 }
                    }
                    empty :: out[0..0]
                    match rejects_empty_scratch(io_value, ^reader, empty) {
                        true => { return 42 }
                        false => { return 2 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_read_exact() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-read-exact-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [3]u8 = @splat([3]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 3)
                    dst_storage : mut [3]u8 = @splat([3]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 3)
                    src[0] = 2
                    src[1] = 3
                    src[2] = 4
                    io_value :: std.io.sync()
                    reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(src)
                    out :: dst
                    std.io.transfers.read_exact(std.io.buffers.BufferReader, io_value, ^reader, out) catch |err| {
                        return 1
                    }
                    return dst[0] + dst[1] + dst[2]
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_write_exact() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-write-exact-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [3]u8 = @splat([3]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 3)
                    dst_storage : mut [3]u8 = @splat([3]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 3)
                    src[0] = 5
                    src[1] = 6
                    src[2] = 7
                    io_value :: std.io.sync()
                    writer : mut std.io.buffers.BufferWriter = std.io.buffer_writer(dst)
                    bytes :: src
                    std.io.transfers.write_all(std.io.buffers.BufferWriter, io_value, ^writer, bytes) catch |err| {
                        return 1
                    }
                    return dst[0] + dst[1] + dst[2]
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(18));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_flush_protocol() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-flush-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    dst_storage : mut [1]u8 = @splat([1]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 1)
                    io_value :: std.io.sync()
                    writer : mut std.io.buffers.BufferWriter = std.io.buffer_writer(dst)
                    std.io.transfers.flush(std.io.buffers.BufferWriter, io_value, ^writer) catch |err| {
                        return 1
                    }
                    return 7
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_copy() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-copy-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [5]u8 = @splat([5]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 5)
                    dst_storage : mut [5]u8 = @splat([5]u8, 0)
                    dst :: @sliceFromPtr(@ptrCast([*]mut u8, ^dst_storage[0]), 5)
                    scratch_storage : mut [2]u8 = @splat([2]u8, 0)
                    scratch :: @sliceFromPtr(@ptrCast([*]mut u8, ^scratch_storage[0]), 2)
                    src[0] = 1
                    src[1] = 2
                    src[2] = 3
                    src[3] = 4
                    src[4] = 5
                    io_value :: std.io.sync()
                    reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(src)
                    writer : mut std.io.buffers.BufferWriter = std.io.buffer_writer(dst)
                    copied := std.io.transfers.copy(std.io.buffers.BufferReader, std.io.buffers.BufferWriter, io_value, ^reader, ^writer, scratch) catch |err| {
                        return 1
                    }
                    match copied == 5 {
                        true => {
                            return dst[0] + dst[1] + dst[2] + dst[3] + dst[4]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(15));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_discard() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-discard-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [4]u8 = @splat([4]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 4)
                    scratch_storage : mut [3]u8 = @splat([3]u8, 0)
                    scratch :: @sliceFromPtr(@ptrCast([*]mut u8, ^scratch_storage[0]), 3)
                    src[0] = 9
                    src[1] = 8
                    src[2] = 7
                    src[3] = 6
                    io_value :: std.io.sync()
                    reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(src)
                    discarded := std.io.transfers.discard(std.io.buffers.BufferReader, io_value, ^reader, scratch) catch |err| {
                        return 1
                    }
                    match discarded == 4 {
                        true => {
                            return 4
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(4));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_read_all_alloc() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-read-all-alloc-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    src_storage : mut [5]u8 = @splat([5]u8, 0)
                    src :: @sliceFromPtr(@ptrCast([*]mut u8, ^src_storage[0]), 5)
                    src[0] = 2
                    src[1] = 4
                    src[2] = 6
                    src[3] = 8
                    src[4] = 10
                    io_value :: std.io.sync()
                    reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(src)
                    backing :: std.mem.CBytesAllocator.{}
                    out := std.io.transfers.read_all_alloc(std.io.buffers.BufferReader, io_value, ^reader, backing.allocator(), std.io.Limit.limited{3}) catch |err| {
                        return 1
                    }
                    match out.len == 3 {
                        true => {
                            return out[0] + out[1] + out[2]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(12));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_limit_helpers() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-limit-helpers-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    bytes_storage : mut [5]u8 = @splat([5]u8, 0)
                    bytes :: @sliceFromPtr(@ptrCast([*]mut u8, ^bytes_storage[0]), 5)
                    bytes[0] = 1
                    bytes[1] = 2
                    bytes[2] = 3
                    bytes[3] = 4
                    bytes[4] = 5

                    limited :: std.io.limit_limited(3)
                    view :: std.io.limit_slice_mut(limited, bytes)
                    match view.len == 3 {
                        true => {}
                        false => {
                            return 1
                        }
                    }

                    remaining_option :: std.io.limit_subtract(limited, 1)
                    match remaining_option {
                        Some(remaining) => {
                            match std.io.limit_to_int(remaining) {
                                Some(value) => {
                                    first : u64 = @intCast(u64, view[0])
                                    second : u64 = @intCast(u64, view[1])
                                    third : u64 = @intCast(u64, view[2])
                                    return @intCast(u8, value + first + second + third)
                                }
                                None => {
                                    return 1
                                }
                            }
                        }
                        None => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(8));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_imported_std_io_time_now_and_sleep() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-time-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    before :: io_value.now(std.io.Clock.real{}) catch |err| {
                        return 1
                    }
                    io_value.sleep(std.io.Timeout.duration{std.io.Duration.{
                        nanoseconds: 1000,
                    }}) catch |err| {
                        return 2
                    }
                    after :: io_value.now(std.io.Clock.real{}) catch |err| {
                        return 3
                    }
                    match after.nanoseconds >= before.nanoseconds {
                        true => {
                            return 7
                        }
                        false => {
                            return 4
                        }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}
