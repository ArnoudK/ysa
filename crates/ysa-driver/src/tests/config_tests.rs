use super::helpers::*;

#[test]
fn host_toolchain_defaults_to_direct_runner() {
    let toolchain =
        resolve_toolchain(host_target().required(), &NativeToolchainOptions::default()).required();
    assert_eq!(toolchain.linker, std::path::PathBuf::from("clang"));
    assert_eq!(toolchain.sysroot, None);
    assert_eq!(toolchain.runner, NativeRunner::Direct);
}
