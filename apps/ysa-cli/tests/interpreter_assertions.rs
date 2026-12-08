//! Exercise interpreter reports through the compiler's source registry and MIR pipeline.

use std::{error::Error, sync::Arc};

#[test]
fn imported_generated_frames_follow_unsaved_source_edits() -> Result<(), Box<dyn Error>> {
    let mut output = ysa_driver::compile_text("src/main.ysa", "main :: proc() i32 { return 0 }")?;
    let helper_text = "pub Box :: comptime proc(T: type) type {\n    return struct {\n        value: T,\n        check :: proc(self: @This()) void {\n            @assert(self.value == 0)\n        }\n    }\n}\npub invoke :: proc() void {\n    item : Box(i32) = Box(i32).{value: 9}\n    item.check()\n}";
    let helper = output.db.insert_source("src/helper.ysa", helper_text);
    output.db.update_source(output.source_id, "helper :: @import(\"./helper.ysa\")\nmain :: proc() i32 {\n    match \"日本\" { _ => { helper.invoke() } }\n    return 0\n}");
    let mut snapshots = Vec::new();
    for shift in [0, 1] {
        output
            .db
            .update_source(helper, format!("{}{helper_text}", "\n".repeat(shift)));
        let result = output.db.mir(output.source_id);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let mir = result.value.ok_or("missing MIR")?;
        let helper_sources = mir
            .functions
            .iter()
            .filter_map(|function| function.source.as_ref())
            .filter(|source| source.path == "src/helper.ysa")
            .collect::<Vec<_>>();
        assert_eq!(helper_sources.len(), 2);
        assert!(Arc::ptr_eq(helper_sources[0], helper_sources[1]));
        snapshots.push((mir, shift));
    }
    // Earlier MIR retains the source version from its own compilation.
    for (mir, shift) in snapshots {
        let Err(error) = ysa_runtime::run_main(&mir) else {
            panic!("expected assertion failure");
        };
        assert_eq!(error.source_path.as_deref(), Some("src/helper.ysa"));
        let report = error.render(None);
        let (_, stack) = report.split_once("  stack:\n").ok_or("missing stack")?;
        let locations = stack
            .lines()
            .map(|line| line.rsplit_once(" at ").map(|(_, location)| location))
            .collect::<Vec<_>>();
        let check = format!("src/helper.ysa:{}:13", 5 + shift);
        let invoke = format!("src/helper.ysa:{}:5", 11 + shift);
        assert_eq!(
            locations,
            [
                Some(check.as_str()),
                Some(invoke.as_str()),
                Some("src/main.ysa:3:25")
            ],
            "{report}"
        );
    }
    Ok(())
}
