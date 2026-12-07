//! Verifies that `ysa run` connects the child's original byte streams.

use std::{
    error::Error,
    fs,
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[test]
fn run_streams_binary_output_and_inherits_standard_input() -> Result<(), Box<dyn Error>> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let directory =
        std::env::temp_dir().join(format!("ysa-run-stdio-{}-{nonce}", std::process::id()));
    fs::create_dir(&directory)?;
    let source = directory.join("main.ysa");
    fs::write(
        &source,
        r#"
std :: @import("std")
main :: proc() u8 {
    io :: std.io.sync()
    streams : mut std.file.Process = std.file.process()
    array : mut [4]u8 = [255, 0, 0, 0]
    buffer :: @sliceFromPtr(@ptrCast([*]mut u8, ^array[0]), 4)
    std.io.transfers.write_all(std.file.File, io, ^streams.stdout, buffer[0..1]) catch |_| { return 1 }
    std.io.transfers.read_exact(std.file.File, io, ^streams.stdin, buffer) catch |_| { return 2 }
    std.io.transfers.write_all(std.file.File, io, ^streams.stdout, buffer) catch |_| { return 3 }
    std.io.transfers.write_all(std.file.File, io, ^streams.stderr, buffer) catch |_| { return 4 }
    return 23
}
"#,
    )?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_ysa"))
        .arg("run")
        .arg(&source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().ok_or("CLI has no stdout")?;
    let (sent, received) = mpsc::channel();
    let reader = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut prefix = [0];
        stdout.read_exact(&mut prefix)?;
        sent.send(prefix).map_err(std::io::Error::other)?;
        let mut output = prefix.to_vec();
        stdout.read_to_end(&mut output)?;
        Ok(output)
    });
    let prefix = match received.recv_timeout(Duration::from_secs(30)) {
        Ok(prefix) => prefix,
        Err(error) => {
            child.kill()?;
            let output = child.wait_with_output()?;
            return Err(format!(
                "no streamed output before input: {error}; {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
    };
    assert_eq!(prefix, [255]);
    let payload = [0, 255, 128, 65];
    let mut stdin = child.stdin.take().ok_or("CLI has no stdin")?;
    stdin.write_all(&payload)?;
    drop(stdin);
    let output = child.wait_with_output()?;
    let stdout = reader.join().map_err(|_| "stdout reader panicked")??;
    assert_eq!(
        output.status.code(),
        Some(23),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout, [255, 0, 255, 128, 65]);
    assert_eq!(output.stderr, payload);
    fs::remove_dir_all(directory)?;
    Ok(())
}
