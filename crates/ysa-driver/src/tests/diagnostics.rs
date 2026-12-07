use super::helpers::*;

#[test]
fn returns_diagnostics_for_invalid_input_before_requesting_mir() {
    let temp_dir = unique_temp_dir("ysa-driver-invalid-before-mir-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() i32 {
                    value := )
                    return 0
                }
            ",
    )
    .required();

    let output = crate::compile::compile_path(source_path.to_str().required()).required();
    assert!(!output.diagnostics.is_empty());
    assert!(output.mir.is_none());
}
#[test]
fn rejects_top_level_non_proc_main_during_native_build() {
    let temp_dir = unique_temp_dir("ysa-driver-main-reserved-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: struct {
                    value : i32,
                }
            ",
    )
    .required();

    match build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(diagnostics.iter().any(|diag| {
                diag.diagnostic
                    .message
                    .contains("reserved for the program entry proc")
            }));
        }
        other => panic!("expected reserved main diagnostics, got {other:?}"),
    }
}
