FROM archlinux:base@sha256:82b1b08faae9d61e3e7e13d562f4d09114d939105b0d59ff34140f3bd418593a
RUN echo 'Server = https://archive.archlinux.org/repos/2026/10/08/$repo/os/$arch' > /etc/pacman.d/mirrorlist \
    && pacman -Syu --noconfirm --needed clang llvm lld gcc mingw-w64-gcc rustup wine \
    && llvm-config --version | grep -q '^23\.1\.' \
    && pacman -Scc --noconfirm
# The Rust version is read from the repository's rust-toolchain.toml at build time.
ARG RUST_TOOLCHAIN
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo
RUN test -n "$RUST_TOOLCHAIN" || { echo 'pass --build-arg RUST_TOOLCHAIN (see docs/native-testing.md)' >&2; exit 1; } \
    && mkdir -p /opt/cargo \
    && rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal --component rustfmt,clippy \
    && rustup default "$RUST_TOOLCHAIN" \
    && rustup target add x86_64-pc-windows-gnu \
    && chmod -R a+rX /opt/rustup /opt/cargo
ENV RUSTUP_TOOLCHAIN=$RUST_TOOLCHAIN CARGO_BUILD_JOBS=10 RUST_TEST_THREADS=10
ENV WINEDEBUG=-all WINEDLLOVERRIDES=winedbg.exe=d
WORKDIR /workspace
