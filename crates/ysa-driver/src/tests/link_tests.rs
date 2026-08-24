use super::helpers::*;

#[test]
fn reports_comptime_compile_error_in_target_selected_link_directive() {
    let temp_dir = unique_temp_dir("ysa-driver-comptime-compile-error-test").required();
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        &source_path,
        r#"
            builtin :: @import("builtin")

            link_for_target :: comptime proc() LinkSet {
                match builtin.target.os {
                    .linux => {
                        @compileError("linux intentionally rejected")
                    }
                    _ => {
                        return @linkSet()
                    }
                }
            }

            @link(link_for_target())

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .required();

    match build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: host_target_for("x86_64", "linux").required(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            let rendered = format!("{diagnostics:?}");
            assert!(rendered.contains("@compileError: linux intentionally rejected"));
        }
        other => panic!("expected compile error diagnostic, got {other:?}"),
    }
}
