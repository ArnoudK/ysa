use super::helpers::*;

const TAGS_C: &str = r#"
    #include <stdint.h>
    #include <stdlib.h>

    typedef struct { uint32_t style; float size; } Text;
    typedef struct { uint64_t a; uint64_t b; uint32_t styles[2]; } Large;

    uint32_t next_style(uint32_t style) { return style + 1; }
    Text make_text(uint32_t style) { Text text = { style, 2.0f }; return text; }
    Large make_large(uint32_t second) { Large large = { 1, 2, { 0, second } }; return large; }
    int32_t call_with_style(int32_t (*f)(uint32_t, int32_t), uint32_t style) { return f(style, 10); }
    int32_t call_with_text(int32_t (*f)(Text), uint32_t style) {
        Text text = { style, 3.0f };
        return f(text);
    }
    void write_style(uint32_t *style) { *style = 7; }
    int32_t test_mode(void) {
        const char *mode = getenv("YSA_TAG_MODE");
        return mode ? atoi(mode) : 0;
    }
"#;

const TAGS_YSA: &str = r#"
    @link(@objectFile("./tags.o"))

    Style :: tag(u32) {
        body,
        muted,
        title,
    }

    Text :: struct { style: Style, size: f32 }
    Large :: struct { a: u64, b: u64, styles: [2]Style }

    next_style :: @extern(.c, "next_style", proc(style: Style) Style)
    raw_next_style :: @extern(.c, "next_style", proc(style: u32) u32)
    make_text :: @extern(.c, "make_text", proc(style: u32) Text)
    make_large :: @extern(.c, "make_large", proc(second: u32) Large)
    call_with_style :: @extern(.c, "call_with_style", proc(f: proc(style: Style, base: i32) i32, style: u32) i32, @callbackBorrowed("f"))
    call_with_text :: @extern(.c, "call_with_text", proc(f: proc(text: Text) i32, style: u32) i32, @callbackBorrowed("f"))
    write_style :: @extern(.c, "write_style", proc(style: ^mut Style) void)
    test_mode :: @extern(.c, "test_mode", proc() i32)

    weight :: proc(style: Style) i32 {
        match style {
            .body => { return 1 }
            .muted => { return 2 }
            .title => { return 3 }
        }
    }

    on_style :: proc(style: Style, base: i32) i32 {
        return base + weight(style)
    }

    on_text :: proc(text: Text) i32 {
        return weight(text.style) + @intFromFloat(i32, text.size)
    }

    main :: proc() i32 {
        match test_mode() {
            0 => {}
            1 => { return weight(next_style(Style.title)) }
            2 => { return weight(make_text(3).style) }
            3 => { return weight(make_large(5).styles[1]) }
            4 => { return call_with_style(on_style, 7) }
            6 => {
                written : mut Style = Style.body
                write_style(^written)
                return weight(written)
            }
            _ => { return call_with_text(on_text, 9) }
        }
        ; The tag is passed to C as its index and comes back as one.
        match raw_next_style(@intCast(u32, 0)) == 1 {
            true => {}
            false => { return 100 }
        }
        returned :: weight(next_style(Style.body)) + weight(make_text(1).style)
        nested :: weight(make_large(2).styles[1])
        passed :: call_with_style(on_style, 2) + call_with_text(on_text, 0)
        return returned + nested + passed
    }
"#;

/// Tags declared `tag(u32)` cross the C ABI as their index. Every value that
/// C hands back is checked against the variants before YSA can match on it.
#[test]
fn represented_tags_cross_the_c_abi_and_are_checked_on_entry() {
    let temp_dir = unique_temp_dir("ysa-driver-ffi-tags").required();
    fs::create_dir_all(&temp_dir).required();
    let c_path = temp_dir.join("tags.c");
    let object_path = temp_dir.join("tags.o");
    fs::write(&c_path, TAGS_C).required();
    compile_c_object(&c_path, &object_path);
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, TAGS_YSA).required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("ffi_tags")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let run = |mode: &str| {
        Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .env("YSA_TAG_MODE", mode)
            .output()
            .required()
    };

    let valid = run("0");
    // 2 (muted) + 2 (muted) + 3 (title) + 13 (10 + title) + 4 (body + 3.0)
    assert_eq!(valid.status.code(), Some(24), "{:?}", valid.stderr);

    for (mode, expected) in [
        (
            "1",
            "checked operation failed in main: native `next_style` returned a `Style` outside its 3 variants",
        ),
        (
            "2",
            "checked operation failed in main: native `make_text` returned a `Style` outside its 3 variants",
        ),
        (
            "3",
            "checked operation failed in main: native `make_large` returned a `Style` outside its 3 variants",
        ),
        (
            "4",
            "main.ysa:30:22: checked operation failed in on_style: native code passed `style` a `Style` outside its 3 variants",
        ),
        (
            "6",
            "checked operation failed in weight: the matched value is none of its type's variants",
        ),
        (
            "5",
            "main.ysa:34:21: checked operation failed in on_text: native code passed `text` a `Style` outside its 3 variants",
        ),
    ] {
        let output = run(mode);
        let report = String::from_utf8(output.stderr).required();
        assert!(!output.status.success(), "mode {mode} succeeded: {report}");
        assert!(
            report.contains(expected),
            "mode {mode}: expected `{expected}` in:\n{report}"
        );
    }
}

/// A tag without a declared representation has no C form, so a C signature
/// that uses one is rejected at the extern declaration.
#[test]
fn unrepresented_tags_are_rejected_in_c_signatures() {
    let temp_dir = unique_temp_dir("ysa-driver-ffi-unrepresented-tag").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    let source = r#"
        Style :: tag { body, title }
        native :: @extern(.c, "native", proc(style: Style) i32)
        main :: proc() i32 { return 0 }
    "#;
    fs::write(&source_path, source).required();
    let result = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    );
    let Err(NativeBuildError::Diagnostics(diagnostics)) = result else {
        panic!("an unrepresented tag in a C signature must be rejected: {result:?}");
    };
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.diagnostic.message.contains(
                "tag `Style` is not supported: only a tag that declares its representation",
            )
        })
        .unwrap_or_else(|| panic!("diagnostic must name the tag: {diagnostics:?}"));
    let span = diagnostic
        .diagnostic
        .span
        .unwrap_or_else(|| panic!("tag diagnostic must have a source location"));
    assert!(source[span.start..span.end].starts_with("@extern("));
}

const EXPORTS_C: &str = r"
    #include <stdint.h>

    typedef struct { uint32_t style; float size; } Text;
    typedef struct { double scale; int32_t code; } Mixed;

    int32_t ysa_weigh_text(Text text);
    int32_t ysa_combine(int32_t first, Mixed mixed, uint32_t style);

    int32_t call_exports(uint32_t style) {
        Text text = { style, 4.0f };
        Mixed mixed = { 2.0, 30 };
        return ysa_weigh_text(text) + ysa_combine(100, mixed, style);
    }
";

const EXPORTS_YSA: &str = r#"
    @link(@objectFile("./exports.o"))

    Style :: tag(u32) { body, muted, title }
    Text :: struct { style: Style, size: f32 }
    Mixed :: struct { scale: f64, code: i32 }

    call_exports :: @extern(.c, "call_exports", proc(style: u32) i32)

    @export(.c, "ysa_weigh_text", weigh_text)
    @export(.c, "ysa_combine", combine)

    weight :: proc(style: Style) i32 {
        match style {
            .body => { return 1 }
            .muted => { return 2 }
            .title => { return 3 }
        }
    }

    weigh_text :: proc(text: Text) i32 {
        return weight(text.style) + @intFromFloat(i32, text.size)
    }

    combine :: proc(first: i32, mixed: Mixed, style: Style) i32 {
        return first + @intFromFloat(i32, mixed.scale) + mixed.code + weight(style)
    }

    main :: proc() i32 {
        return call_exports(2)
    }
"#;

/// Exports take structs and represented tags by value through their C-ABI
/// entry point, and check the tags C passes them like callbacks do.
#[test]
fn exports_take_aggregates_and_tags_from_c() {
    let temp_dir = unique_temp_dir("ysa-driver-ffi-tag-exports").required();
    fs::create_dir_all(&temp_dir).required();
    let c_path = temp_dir.join("exports.c");
    let object_path = temp_dir.join("exports.o");
    fs::write(&c_path, EXPORTS_C).required();
    compile_c_object(&c_path, &object_path);
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, EXPORTS_YSA).required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("ffi_tag_exports")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    // (3 + 4) + (100 + 2 + 30 + 3)
    assert_eq!(output.status.code(), Some(142), "{:?}", output.stderr);
}
