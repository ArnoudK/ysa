#!/usr/bin/env python3
"""Build and run shared runtime fixtures on Linux, Wine, or native Windows."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import shutil
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SHARED = ["allocators", "files", "directories", "network", "threads", "futures", "gc_ffi", "gc_blocking_io", "process_io", "common_io", "socket_options", "path_strings"]


def run(command, cwd, env=None, timeout=180):
    result = subprocess.run(command, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    if result.returncode:
        raise RuntimeError(f"Command failed ({result.returncode}): {command}\n{result.stdout}{result.stderr}")
    return result


def build(args, output, targets):
    compiler = args.ysa.resolve()
    cases = [(name, ROOT / "tests/native" / f"{name}.ysa") for name in SHARED]
    cases.append(("file_errors", ROOT / "e2e/cases/stdlib/file_errors_hosted.ysa"))
    cases.append(("poll", ROOT / "tests/native/poll.ysa"))
    manifest = []
    for target in targets:
        target_cases = cases + ([("windows_services", ROOT / "crates/ysa-driver/src/tests/windows/services.ysa")]
                                if target == "x86_64-windows" else [])
        for profile in ("debug", "release"):
            for name, source in target_cases:
                relative = Path(target, profile, name + (".exe" if target == "x86_64-windows" else ""))
                executable = output / relative
                executable.parent.mkdir(parents=True, exist_ok=True)
                command = [str(compiler), "build", str(source), "--target", target, "-o", str(executable)]
                if profile == "release":
                    command.append("--release")
                run(command, ROOT)
                manifest.append({"target": target, "profile": profile, "name": name, "executable": relative.as_posix()})
                print(f"built {target}/{profile}/{name}", flush=True)
            triple = "x86_64-pc-windows-gnu" if target == "x86_64-windows" else "x86_64-unknown-linux-gnu"
            command = ["cargo", "test", "-p", "ysa-alloc-runtime", "--target", triple,
                       "-j", "10", "--no-run", "--message-format=json"]
            if profile == "release":
                command.append("--release")
            result = run(command, ROOT)
            executables = [item["executable"] for line in result.stdout.splitlines()
                           if (item := json.loads(line)).get("reason") == "compiler-artifact"
                           and item.get("executable") and item.get("profile", {}).get("test")]
            if len(executables) != 1:
                raise RuntimeError(f"Expected one runtime test executable, received {executables}")
            relative = Path(target, profile, "runtime-tests" + (".exe" if target == "x86_64-windows" else ""))
            shutil.copyfile(executables[0], output / relative)
            (output / relative).chmod(0o755)
            manifest.append({"target": target, "profile": profile, "name": "runtime-tests",
                             "executable": relative.as_posix(), "args": ["--test-threads=10"]})
    (output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


def execute(output, targets):
    with tempfile.TemporaryDirectory(prefix="ysa-native-matrix-") as temporary:
        execute_in(output, targets, Path(temporary))


def execute_in(output, targets, temporary):
    manifest = json.loads((output / "manifest.json").read_text())
    selected = [case for case in manifest if case["target"] in targets]
    if not selected:
        raise ValueError("No test artifacts match the selected targets")
    env = dict(os.environ)
    env.update(WINEDEBUG="-all", WINEDLLOVERRIDES="winedbg.exe=d")
    env["WINEPREFIX"] = str(temporary / "wine")
    if os.name == "nt":
        env["YSA_REQUIRE_DIRECTORY_RENAME"] = "1"
    for case in selected:
        executable = output / case["executable"]
        work_root = temporary / case["target"] / case["profile"]
        work_root.mkdir(parents=True, exist_ok=True)
        work = tempfile.mkdtemp(prefix=case["name"] + "-", dir=work_root)
        command = [str(executable), *case.get("args", [])]
        if case["name"] == "process_io":
            child_path = str(executable)
            if case["target"] == "x86_64-windows" and os.name != "nt":
                child_path = "Z:" + child_path.replace("/", "\\")
            command.append(child_path)
        if case["target"] == "x86_64-windows" and os.name != "nt":
            command.insert(0, "wine")
        run(command, work, env, timeout=60)
        print(f"passed {case['target']}/{case['profile']}/{case['name']}", flush=True)
    print(f"{len(selected)} native runtime checks passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "out/native-matrix")
    parser.add_argument("--ysa", type=Path, default=ROOT / "target/debug/ysa")
    parser.add_argument("--target", action="append", choices=["x86_64-linux", "x86_64-windows"])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--build-only", action="store_true")
    mode.add_argument("--run-only", action="store_true")
    args = parser.parse_args()
    targets = args.target or (["x86_64-windows"] if os.name == "nt" else ["x86_64-linux", "x86_64-windows"])
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if not args.run_only:
        build(args, output, targets)
    if not args.build_only:
        execute(output, targets)


if __name__ == "__main__":
    main()
