use super::helpers::*;

#[test]
fn builds_and_runs_a_native_host_executable_with_string_match() {
    let temp_dir = unique_temp_dir("ysa-driver-string-match-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    value :: "yes"
                    match value {
                        "yes" => {
                            return 7
                        }
                        _ => {
                            return 0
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
#[test]
fn builds_and_runs_a_native_host_executable_with_structs() {
    let temp_dir = unique_temp_dir("ysa-driver-struct-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Vec2 :: struct {
                    x : i32,
                    y : i32,
                }

                main :: proc() i32 {
                    point : Vec2 : Vec2.{
                        x: 40,
                        y: 2,
                    }
                    return point.x + point.y
                }
            ",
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
fn builds_and_runs_field_access_on_a_call_result_once() {
    let temp_dir = unique_temp_dir("ysa-driver-call-result-field-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                make_pair :: proc(calls: ^mut i32) Pair {
                    calls^ = calls^ + 1
                    return Pair.{left: 1, right: 42}
                }

                main :: proc() i32 {
                    calls : mut i32 = 0
                    result :: make_pair(^calls).right
                    match calls == 1 {
                        true => {
                            return result
                        }
                        false => {
                            return 0
                        }
                    }
                }
            ",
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
fn builds_and_runs_a_native_host_executable_with_mut_struct_param_calls() {
    let temp_dir = unique_temp_dir("ysa-driver-struct-mut-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                swap_field :: proc(pair: ^mut Pair) {
                    temp :: pair^.left
                    pair^.left = pair^.right
                    pair^.right = temp
                }

                main :: proc() i32 {
                    pair : mut Pair = Pair.{
                        left: 10,
                        right: 32,
                    }
                    swap_field(^pair)
                    return pair.left
                }
            ",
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
    assert_eq!(output.status.code(), Some(32));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_inclusive_max_bound_range() {
    let temp_dir = unique_temp_dir("ysa-driver-inclusive-range-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() i32 {
                    start : i32 = 2147483647
                    count : i32 = 0
                    for start..=start |value| {
                        count = count + 1
                    }
                    match count {
                        1 => {
                            return 0
                        }
                        _ => {
                            return 1
                        }
                    }
                }
            ",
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_nested_pointer_field_write() {
    let temp_dir = unique_temp_dir("ysa-driver-nested-pointer-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                main :: proc() i32 {
                    pair : mut Pair = Pair.{
                        left: 10,
                        right: 32,
                    }
                    ptr :: ^pair
                    ptr_ptr :: ^ptr
                    ptr_ptr^^.left = 77
                    return pair.left
                }
            ",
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
    assert_eq!(output.status.code(), Some(77));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_nested_struct_pointer_chain() {
    let temp_dir = unique_temp_dir("ysa-driver-nested-struct-chain-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Tail :: struct {
                    value : i32,
                }

                Node :: struct {
                    value : i32,
                    next : ^Tail,
                }

                List :: struct {
                    head : ^Node,
                }

                main :: proc() i32 {
                    tail : Tail = Tail.{
                        value: 32,
                    }
                    head : Node = Node.{
                        value: 10,
                        next: ^tail,
                    }
                    list : List = List.{
                        head: ^head,
                    }
                    return list.head^.value + list.head^.next^.value
                }
            ",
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
fn builds_and_runs_a_native_host_executable_with_option_pointer_match_chain() {
    let temp_dir = unique_temp_dir("ysa-driver-option-pointer-chain-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Node :: struct {
                    value : i32,
                    next : ?^Node,
                }

                main :: proc() i32 {
                    tail : Node = Node.{
                        value: 32,
                        next: None,
                    }
                    head : Node = Node.{
                        value: 10,
                        next: Some(^tail),
                    }
                    match head.next {
                        Some(node) => {
                            return head.value + node^.value
                        }
                        None => {
                            return 0
                        }
                    }
                }
            ",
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
fn builds_and_runs_a_native_host_executable_with_tag_match() {
    let temp_dir = unique_temp_dir("ysa-driver-tag-match-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                MyTag :: tag {
                    num : i32,
                    flag : bool,
                }

                main :: proc() i32 {
                    value : MyTag = MyTag.num{7}
                    match value {
                        .num |item| => {
                            return item
                        }
                        .flag |_| => {
                            return 0
                        }
                    }
                }
            ",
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
fn builds_and_runs_a_native_host_executable_with_tag_struct_payload() {
    let temp_dir = unique_temp_dir("ysa-driver-tag-struct-payload-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                MyTag :: tag {
                    pair : Pair,
                    flag : bool,
                }

                main :: proc() i32 {
                    value : MyTag = MyTag.pair{Pair.{
                        left: 10,
                        right: 32,
                    }}
                    match value {
                        .pair |item| => {
                            return item.right
                        }
                        .flag |_| => {
                            return 0
                        }
                    }
                }
            ",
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
    assert_eq!(output.status.code(), Some(32));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_empty_tag_variant() {
    let temp_dir = unique_temp_dir("ysa-driver-tag-empty-variant-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                MyTag :: tag {
                    empty : void,
                    int : i32,
                }

                main :: proc() i32 {
                    value : MyTag = MyTag.empty{}
                    match value {
                        .empty => {
                            return 0
                        }
                        .int |item| => {
                            return item
                        }
                    }
                }
            ",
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_float_literals_and_ordered_comparisons() {
    let temp_dir = unique_temp_dir("ysa-driver-float-ops-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() i32 {
                    a : f32 = 1.5
                    b : f32 = 2.0
                    sum : f32 = a +. b
                    less : bool = sum <. 4.0
                    equal : bool = sum ==. 3.5
                    ok : bool = not false

                    match less {
                        true => {
                            match equal {
                                true => {
                                    match ok {
                                        true => {
                                            return 0
                                        }
                                        false => {
                                            return 3
                                        }
                                    }
                                }
                                false => {
                                    return 2
                                }
                            }
                        }
                        false => {
                            return 1
                        }
                    }
                }
            ",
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_float_proc_params_and_returns() {
    let temp_dir = unique_temp_dir("ysa-driver-float-proc-signature-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                scale :: proc(value: f32, factor: f32) f32 {
                    return value *. factor
                }

                bias :: proc(value: f32) f32 {
                    return value +. 1.5
                }

                main :: proc() i32 {
                    scaled : f32 = scale(2.0, 3.0)
                    shifted : f32 = bias(scaled)

                    match shifted ==. 7.5 {
                        true => {
                            return 0
                        }
                        false => {
                            return 1
                        }
                    }
                }
            ",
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_nested_float_struct_updates() {
    let temp_dir = unique_temp_dir("ysa-driver-nested-float-struct-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Vector2 :: struct {
                    x : f32,
                    y : f32,
                }

                Transform :: struct {
                    position : Vector2,
                    velocity : Vector2,
                }

                step :: proc(state: Transform, dt: f32) Transform {
                    return Transform.{
                        position: Vector2.{
                            x: state.position.x +. state.velocity.x *. dt,
                            y: state.position.y +. state.velocity.y *. dt,
                        },
                        velocity: state.velocity,
                    }
                }

                main :: proc() i32 {
                    state : Transform = Transform.{
                        position: Vector2.{ x: 1.0, y: 2.0 },
                        velocity: Vector2.{ x: 4.0, y: 6.0 },
                    }
                    next : Transform = step(state, 0.5)

                    match next.position.x ==. 3.0 {
                        true => {
                            match next.position.y ==. 5.0 {
                                true => {
                                    return 0
                                }
                                false => {
                                    return 2
                                }
                            }
                        }
                        false => {
                            return 1
                        }
                    }
                }
            ",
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_raylib_color_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping raylib ABI integration test because aggregate C ABI tests currently target Linux x86_64 only"
        );
        return;
    }
    if !has_pkg_config_library("raylib") {
        eprintln!("skipping raylib ABI integration test because `raylib` is not installed");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-raylib-color-abi-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@systemLibrary("raylib"))

                Color :: struct {
                    r : u8,
                    g : u8,
                    b : u8,
                    a : u8,
                }

                GetColor :: @extern(.c, "GetColor", proc(hexValue: u32) Color)
                ColorToInt :: @extern(.c, "ColorToInt", proc(color: Color) i32)

                main :: proc() i32 {
                    color : Color = GetColor(287454020)
                    roundtrip : i32 = ColorToInt(color)
                    match roundtrip {
                        287454020 => {
                            return 0
                        }
                        _ => {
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_raylib_vector4_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping raylib ABI integration test because aggregate C ABI tests currently target Linux x86_64 only"
        );
        return;
    }
    if !has_pkg_config_library("raylib") {
        eprintln!("skipping raylib ABI integration test because `raylib` is not installed");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-raylib-vector4-abi-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@systemLibrary("raylib"))

                Vector4 :: struct {
                    x : f32,
                    y : f32,
                    z : f32,
                    w : f32,
                }

                Color :: struct {
                    r : u8,
                    g : u8,
                    b : u8,
                    a : u8,
                }

                Vector4Zero :: @extern(.c, "Vector4Zero", proc() Vector4)
                Vector4One :: @extern(.c, "Vector4One", proc() Vector4)
                Vector4Add :: @extern(.c, "Vector4Add", proc(lhs: Vector4, rhs: Vector4) Vector4)
                ColorFromNormalized :: @extern(.c, "ColorFromNormalized", proc(normalized: Vector4) Color)

                main :: proc() i32 {
                    base : Vector4 = Vector4Zero()
                    ones : Vector4 = Vector4One()
                    normalized : Vector4 = Vector4Add(base, ones)
                    color : Color = ColorFromNormalized(normalized)
                    match color.r {
                        255 => {
                            match color.g {
                                255 => {
                                    match color.b {
                                        255 => {
                                            match color.a {
                                                255 => {
                                                    return 0
                                                }
                                                _ => {
                                                    return 1
                                                }
                                            }
                                        }
                                        _ => {
                                            return 1
                                        }
                                    }
                                }
                                _ => {
                                    return 1
                                }
                            }
                        }
                        _ => {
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_raylib_rectangle_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping raylib ABI integration test because aggregate C ABI tests currently target Linux x86_64 only"
        );
        return;
    }
    if !has_pkg_config_library("raylib") {
        eprintln!("skipping raylib ABI integration test because `raylib` is not installed");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-raylib-rectangle-abi-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@systemLibrary("raylib"))

                Rectangle :: struct {
                    x : f32,
                    y : f32,
                    width : f32,
                    height : f32,
                }

                CheckCollisionRecs :: @extern(.c, "CheckCollisionRecs", proc(left: Rectangle, right: Rectangle) bool)
                GetCollisionRec :: @extern(.c, "GetCollisionRec", proc(left: Rectangle, right: Rectangle) Rectangle)

                main :: proc() i32 {
                    left : Rectangle = Rectangle.{
                        x: 0.0,
                        y: 0.0,
                        width: 4.0,
                        height: 4.0,
                    }
                    right : Rectangle = Rectangle.{
                        x: 2.0,
                        y: 1.0,
                        width: 5.0,
                        height: 6.0,
                    }
                    overlap : Rectangle = GetCollisionRec(left, right)
                    match CheckCollisionRecs(left, right) {
                        true => {
                            match overlap.x ==. 2.0 {
                                true => {
                                    match overlap.y ==. 1.0 {
                                        true => {
                                            match overlap.width ==. 2.0 {
                                                true => {
                                                    match overlap.height ==. 3.0 {
                                                        true => {
                                                            return 0
                                                        }
                                                        false => {
                                                            return 1
                                                        }
                                                    }
                                                }
                                                false => {
                                                    return 1
                                                }
                                            }
                                        }
                                        false => {
                                            return 1
                                        }
                                    }
                                }
                                false => {
                                    return 1
                                }
                            }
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_pointer_length_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping pointer-length struct ABI test because it currently targets Linux x86_64 only"
        );
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-pointer-length-struct-abi-test").required();
    fs::create_dir_all(&temp_dir).required();

    let c_path = temp_dir.join("pair.c");
    let object_path = temp_dir.join("pair.o");
    fs::write(
        &c_path,
        r"
            #include <stdint.h>

            typedef struct {
                const unsigned char *ptr;
                uintptr_t len;
            } Pair;

            Pair pair_identity(Pair value) {
                return value;
            }

            int pair_is_hello(Pair value) {
                return value.len == 5 && value.ptr[0] == 'h';
            }
        ",
    )
    .required();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@objectFile("./pair.o"))

                Pair :: struct {
                    ptr : [*]u8,
                    len : u64,
                }

                pair_identity :: @extern(.c, "pair_identity", proc(value: Pair) Pair)
                pair_is_hello :: @extern(.c, "pair_is_hello", proc(value: Pair) bool)

                main :: proc() i32 {
                    text : string = "hello"
                    value : Pair = Pair.{
                        ptr: text.ptr,
                        len: 5,
                    }
                    match pair_is_hello(pair_identity(value)) {
                        true => {
                            return 0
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
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_bool_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!("skipping bool struct ABI test because it currently targets Linux x86_64 only");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-extern-bool-struct-abi-test").required();
    fs::create_dir_all(&temp_dir).required();

    let c_path = temp_dir.join("flags.c");
    let object_path = temp_dir.join("flags.o");
    fs::write(
        &c_path,
        r"
            typedef struct {
                _Bool enabled;
                int code;
            } Flags;

            Flags flags_identity(Flags value) {
                return value;
            }
        ",
    )
    .required();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@objectFile("./flags.o"))

                Flags :: struct {
                    enabled : bool,
                    code : i32,
                }

                flags_identity :: @extern(.c, "flags_identity", proc(value: Flags) Flags)

                main :: proc() i32 {
                    value : Flags = Flags.{
                        enabled: true,
                        code: 7,
                    }
                    result : Flags = flags_identity(value)
                    match result.enabled {
                        true => {
                            return result.code
                        }
                        false => {
                            return 0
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
#[test]
fn builds_and_runs_a_native_host_executable_with_nested_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!("skipping nested struct ABI test because it currently targets Linux x86_64 only");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-extern-nested-struct-abi-test").required();
    fs::create_dir_all(&temp_dir).required();

    let c_path = temp_dir.join("outer.c");
    let object_path = temp_dir.join("outer.o");
    fs::write(
        &c_path,
        r"
            typedef struct {
                int value;
            } Inner;

            typedef struct {
                Inner inner;
            } Outer;

            Outer outer_identity(Outer value) {
                return value;
            }
        ",
    )
    .required();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@objectFile("./outer.o"))

                Inner :: struct {
                    value : i32,
                }

                Outer :: struct {
                    inner : Inner,
                }

                outer_identity :: @extern(.c, "outer_identity", proc(value: Outer) Outer)

                main :: proc() i32 {
                    value : Outer = Outer.{
                        inner: Inner.{
                            value: 7,
                        },
                    }
                    result : Outer = outer_identity(value)
                    return result.inner.value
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
fn builds_and_runs_a_native_host_executable_with_mixed_float_plain_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping mixed float/plain struct ABI test because it currently targets Linux x86_64 only"
        );
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-extern-mixed-float-plain-abi-test").required();
    fs::create_dir_all(&temp_dir).required();

    let c_path = temp_dir.join("mixed.c");
    let object_path = temp_dir.join("mixed.o");
    fs::write(
        &c_path,
        r"
            typedef struct {
                float scale;
                int code;
            } Mixed;

            Mixed mixed_identity(Mixed value) {
                return value;
            }
        ",
    )
    .required();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@objectFile("./mixed.o"))

                Mixed :: struct {
                    scale : f32,
                    code : i32,
                }

                mixed_identity :: @extern(.c, "mixed_identity", proc(value: Mixed) Mixed)

                main :: proc() i32 {
                    value : Mixed = Mixed.{
                        scale: 1.0,
                        code: 7,
                    }
                    result : Mixed = mixed_identity(value)
                    match result.scale ==. 1.0 {
                        true => {
                            return result.code
                        }
                        false => {
                            return 0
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

const C_AGGREGATE_RETURNS_SOURCE: &str = r"
            #include <stdint.h>

            typedef struct { uint8_t a, b, c; } Bytes3;
            typedef struct { uint32_t a, b, c; } Triple;
            typedef struct { float a, b, c, d; } Hfa4;
            typedef struct { double scale; int32_t code; } Mixed;
            typedef struct { uint64_t a, b, c; } Large;

            Bytes3 c_make_bytes3(void) { return (Bytes3){1, 2, 3}; }
            Triple c_make_triple(void) { return (Triple){10, 20, 30}; }
            Hfa4 c_make_hfa4(void) { return (Hfa4){1.0f, 2.0f, 3.0f, 4.0f}; }
            Mixed c_make_mixed(void) { return (Mixed){2.5, 9}; }
            Large c_make_large(void) { return (Large){100, 200, 300}; }

            extern Bytes3 ysa_make_bytes3(void);
            extern Triple ysa_make_triple(void);
            extern Hfa4 ysa_make_hfa4(void);
            extern Mixed ysa_make_mixed(void);
            extern Large ysa_make_large(void);

            int validate_ysa_aggregate_returns(void) {
                Bytes3 bytes = ysa_make_bytes3();
                Triple triple = ysa_make_triple();
                Hfa4 hfa = ysa_make_hfa4();
                Mixed mixed = ysa_make_mixed();
                Large large = ysa_make_large();

                return bytes.a != 1 || bytes.b != 2 || bytes.c != 3
                    || triple.a != 10 || triple.b != 20 || triple.c != 30
                    || hfa.a != 1.0f || hfa.b != 2.0f || hfa.c != 3.0f || hfa.d != 4.0f
                    || mixed.scale != 2.5 || mixed.code != 9
                    || large.a != 100 || large.b != 200 || large.c != 300;
            }
        ";

const YSA_AGGREGATE_RETURNS_SOURCE: &str = r#"
            @link(@objectFile("./aggregate_returns.o"))

            Bytes3 :: struct { a: u8, b: u8, c: u8 }
            Triple :: struct { a: u32, b: u32, c: u32 }
            Hfa4 :: struct { a: f32, b: f32, c: f32, d: f32 }
            Mixed :: struct { scale: f64, code: i32 }
            Large :: struct { a: u64, b: u64, c: u64 }

            c_make_bytes3 :: @extern(.c, "c_make_bytes3", proc() Bytes3)
            c_make_triple :: @extern(.c, "c_make_triple", proc() Triple)
            c_make_hfa4 :: @extern(.c, "c_make_hfa4", proc() Hfa4)
            c_make_mixed :: @extern(.c, "c_make_mixed", proc() Mixed)
            c_make_large :: @extern(.c, "c_make_large", proc() Large)
            validate_ysa_aggregate_returns :: @extern(.c, "validate_ysa_aggregate_returns", proc() i32)

            @export(.c, "ysa_make_bytes3", make_bytes3)
            @export(.c, "ysa_make_triple", make_triple)
            @export(.c, "ysa_make_hfa4", make_hfa4)
            @export(.c, "ysa_make_mixed", make_mixed)
            @export(.c, "ysa_make_large", make_large)

            make_bytes3 :: proc() Bytes3 {
                return Bytes3.{a: 1, b: 2, c: 3}
            }

            make_triple :: proc() Triple {
                return Triple.{a: 10, b: 20, c: 30}
            }

            make_hfa4 :: proc() Hfa4 {
                return Hfa4.{a: 1.0, b: 2.0, c: 3.0, d: 4.0}
            }

            make_mixed :: proc() Mixed {
                return Mixed.{scale: 2.5, code: 9}
            }

            make_large :: proc() Large {
                return Large.{a: 100, b: 200, c: 300}
            }

            main :: proc() i32 {
                bytes : Bytes3 : c_make_bytes3()
                triple : Triple : c_make_triple()
                hfa : Hfa4 : c_make_hfa4()
                mixed : Mixed : c_make_mixed()
                large : Large : c_make_large()

                match hfa.a ==. 1.0 {
                    true => {}
                    false => { return 1 }
                }
                match hfa.b ==. 2.0 {
                    true => {}
                    false => { return 2 }
                }
                match hfa.c ==. 3.0 {
                    true => {}
                    false => { return 3 }
                }
                match hfa.d ==. 4.0 {
                    true => {}
                    false => { return 4 }
                }
                match mixed.scale ==. 2.5 {
                    true => {}
                    false => { return 5 }
                }

                sum : i32 = @intCast(i32, bytes.a) + @intCast(i32, bytes.b) + @intCast(i32, bytes.c) + @intCast(i32, triple.a) + @intCast(i32, triple.b) + @intCast(i32, triple.c) + mixed.code + @intCast(i32, large.a) + @intCast(i32, large.b) + @intCast(i32, large.c)
                return sum - 675 + validate_ysa_aggregate_returns()
            }
        "#;

#[test]
fn builds_and_runs_bidirectional_native_c_aggregate_returns() {
    let temp_dir = unique_temp_dir("ysa-driver-c-aggregate-return-abi-test").required();
    fs::create_dir_all(&temp_dir).required();

    let c_path = temp_dir.join("aggregate_returns.c");
    let object_path = temp_dir.join("aggregate_returns.o");
    fs::write(&c_path, C_AGGREGATE_RETURNS_SOURCE).required();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, YSA_AGGREGATE_RETURNS_SOURCE).required();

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
    assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}
