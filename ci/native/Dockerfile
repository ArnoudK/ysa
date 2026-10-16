FROM archlinux:base@sha256:82b1b08faae9d61e3e7e13d562f4d09114d939105b0d59ff34140f3bd418593a
RUN echo 'Server = https://archive.archlinux.org/repos/2026/10/08/$repo/os/$arch' > /etc/pacman.d/mirrorlist \
    && pacman -Syu --noconfirm --needed clang llvm lld gcc mingw-w64-gcc rustup python wine \
    && llvm-config --version | grep -q '^23\.1\.' \
    && pacman -Scc --noconfirm
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo
RUN mkdir -p /opt/cargo \
    && rustup toolchain install 1.97.1 --profile minimal \
    && rustup default 1.97.1 \
    && rustup target add x86_64-pc-windows-gnu \
    && chmod -R a+rX /opt/rustup /opt/cargo
ENV RUSTUP_TOOLCHAIN=1.97.1 CARGO_BUILD_JOBS=10 RUST_TEST_THREADS=10
ENV WINEDEBUG=-all WINEDLLOVERRIDES=winedbg.exe=d
WORKDIR /workspace
