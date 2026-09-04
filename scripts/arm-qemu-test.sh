#!/usr/bin/env sh
# Runs one kernel-direct YSA program on a real AArch64 kernel through
# qemu-system-aarch64. Usage: arm-qemu-test.sh <program.ysa> [expected-status]
set -e
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
  echo "usage: $0 <program.ysa> [expected-status]" >&2
  exit 2
fi
PROGRAM="$1"
EXPECTED_STATUS="${2:-0}"
case "$EXPECTED_STATUS" in
  ''|*[!0-9]*)
    echo "expected status must be an integer from 0 through 255" >&2
    exit 2
    ;;
esac
if [ "$EXPECTED_STATUS" -gt 255 ]; then
  echo "expected status must be an integer from 0 through 255" >&2
  exit 2
fi
WORK="out/arm-linux"
KERNEL="$WORK/vmlinuz-virt"
KERNEL_URL="https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/aarch64/netboot/vmlinuz-virt"
KERNEL_SHA256="573d0eb4713fc7b631e7242a95fa9d048c60365993658b24d5106a69d0a0e7f2"
KERNEL_TEMP="$KERNEL.tmp.$$"
trap 'rm -f "$KERNEL_TEMP"' EXIT HUP INT TERM
mkdir -p "$WORK/rootfs"
if [ ! -f "$KERNEL" ] || ! printf '%s  %s\n' "$KERNEL_SHA256" "$KERNEL" | sha256sum -c - >/dev/null 2>&1; then
  curl -sfL -o "$KERNEL_TEMP" "$KERNEL_URL"
  printf '%s  %s\n' "$KERNEL_SHA256" "$KERNEL_TEMP" | sha256sum -c - >/dev/null
  mv "$KERNEL_TEMP" "$KERNEL"
fi
cargo build -p ysa-cli --bin ysa >/dev/null
target/debug/ysa build "$PROGRAM" --nolibc --target aarch64-linux -o "$WORK/rootfs/init" >/dev/null
(cd "$WORK/rootfs" && find . | cpio -o -H newc 2>/dev/null | gzip) > "$WORK/initramfs.cpio.gz"
set +e
OUTPUT=$(timeout 60 qemu-system-aarch64 -M virt -cpu cortex-a57 -m 512M \
    -kernel "$KERNEL" \
    -initrd "$WORK/initramfs.cpio.gz" \
    -append "console=ttyAMA0 rdinit=/init" \
    -nographic 2>&1)
STATUS=$?
set -e
printf '%s\n' "$OUTPUT"
case "$STATUS" in
  0|124) ;;
  *) exit 1 ;;
esac
EXPECTED_EXIT=$(printf 'exitcode=0x%08x' "$((EXPECTED_STATUS << 8))")
printf '%s\n' "$OUTPUT" | grep -Fq "$EXPECTED_EXIT"
