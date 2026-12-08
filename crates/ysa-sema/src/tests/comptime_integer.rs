use super::comptime_cleanup::evaluate;
use crate::{ComptimeValue, Type};

#[test]
fn comptime_integers_preserve_types_through_values_and_operations() {
    let source = r#"
        Failure :: error { bad }
        Count :: struct { value: u8 }
        Packet :: tag { small: u8 }
        pass :: comptime proc(value: u8) Failure!u8 { return value }
        Check :: comptime proc() u64 {
            counter : i32 = 0
            while counter < 3 { counter = counter + 1 }
            @assert(counter == 3)
            count : mut Count = Count.{ value: 250 }
            count.value = count.value +| @intCast(u8, 10)
            @assert(count.value == 255)
            values : []u8 = [250, 5]
            total : u8 = 0
            for values |item| { total = total +| item }
            total = pass(total) catch |_| {
                @compileError("unexpected error")
                give 0
            }
            @assert(total == 255)
            packet :: Packet.small{250}
            match packet { .small |payload| => { @assert(payload +| @intCast(u8, 10) == 255) } }
            top : i8 = 127
            step : i8 = 1
            @assert(top +% step == -128)
            @assert(@truncate(i8, @intCast(i16, 255)) == -1)
            @assert(@intCast(u16, @truncate(u8, @intCast(u16, 511))) == 255)
            high : u64 = 9223372036854775807
            high = high + 1
            lower :: high - 1
            highest :: lower + high
            @assert(highest > high)
            one : u64 = 1
            @assert(highest +% one == 0)
            @assert(highest +| one == highest)
            @assert(highest bShr @intCast(u64, 63) == 1)
            @assert(one bRotL highest == high)
            for highest..=highest |edge| { @assert(edge == highest) }
            return highest
        }
    "#;
    let result = evaluate(source, vec![]);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(
        result.value,
        Some(ComptimeValue::Int {
            value: -1,
            ty: Type::U64
        })
    );
}

#[test]
fn comptime_integer_failures_are_located_and_skip_cleanup() {
    for (op, left, right, reason) in [
        ("+", 127, 1, "overflows `i8`"),
        ("-", -128, 1, "overflows `i8`"),
        ("*", 64, 2, "overflows `i8`"),
        ("/", 7, 0, "by zero"),
        ("%", 7, 0, "by zero"),
        ("/", -128, -1, "overflows `i8`"),
        ("%", -128, -1, "overflows `i8`"),
        ("bShl", 1, 8, "shift count `8`"),
        ("bShr", 1, -1, "shift count `-1`"),
    ] {
        let expression = format!("left {op} right");
        let source = format!(
            r#"
            Check :: comptime proc(left: i8, right: i8) i8 {{
                defer {{ @compileError("cleanup must not run after a trap") }}
                return {expression}
            }}
        "#
        );
        let result = evaluate(
            &source,
            vec![ComptimeValue::integer(left), ComptimeValue::integer(right)],
        );
        assert!(result.value.is_none());
        assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
        let diagnostic = &result.diagnostics[0];
        assert!(diagnostic.message.contains(reason), "{diagnostic:?}");
        assert_eq!(
            diagnostic.source_path.as_deref(),
            Some("cleanup-comptime.ysa")
        );
        let Some(span) = diagnostic.span else {
            panic!("missing integer operation location")
        };
        assert_eq!(&source[span.start..span.end], op);
    }
}
