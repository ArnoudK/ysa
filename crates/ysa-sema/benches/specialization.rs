//! Specialization identity and repeated-type costs; input construction is not timed.

mod structural;

use std::{
    collections::{HashMap, HashSet},
    hint::black_box,
    sync::Arc,
    time::Instant,
};
use structural::StructuralTypeKey;
use ysa_sema::{
    AggregateType, DeclId, ModuleKey, ProcTypeParam, Type, specialization_key_from_type_args,
};

fn nested(mut ty: Type, depth: usize) -> Type {
    for _ in 0..depth {
        ty = Type::Pointer {
            pointee: Arc::new(ty),
            mutable: true,
        };
    }
    ty
}

fn median(name: &str, mut run: impl FnMut()) {
    let mut samples = Vec::with_capacity(9);
    for _ in 0..9 {
        let start = Instant::now();
        run();
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    println!("{name}: median {} us", samples[4].as_micros());
}

fn main() {
    structural::verify_identity();
    let unique: Vec<_> = (0..5_000)
        .map(|index| {
            vec![(
                "T".to_string(),
                Type::FixedArray {
                    element: Arc::new(Type::Aggregate(AggregateType {
                        decl_id: DeclId(index),
                        module_key: Some(ModuleKey::SourcePath("specialization.ysa".into())),
                        generated_identity: None,
                        name: "Item".into(),
                    })),
                    len: u64::from(index),
                },
            )]
        })
        .collect();
    let repeated = vec![("T".to_string(), nested(Type::I32, 32))];
    let primitive = vec![("T".to_string(), Type::I32)];
    let proc_ty = Type::Proc {
        params: (0..16)
            .map(|index| ProcTypeParam {
                name: format!("p{index}"),
                ty: nested(Type::I32, 8),
            })
            .collect(),
        return_type: Arc::new(nested(Type::I32, 8)),
    };
    let proc_args = vec![("T".to_string(), proc_ty.clone())];
    median("distinct_specializations_5000", || {
        for args in &unique {
            drop(black_box(specialization_key_from_type_args(black_box(
                args,
            ))));
        }
    });
    median("nested_type_keys_5000", || {
        for _ in 0..5_000 {
            drop(black_box(specialization_key_from_type_args(black_box(
                &repeated,
            ))));
        }
    });
    median("procedure_type_keys_5000", || {
        for _ in 0..5_000 {
            drop(black_box(specialization_key_from_type_args(black_box(
                &proc_args,
            ))));
        }
    });
    for (name, inputs) in [
        ("primitive", vec![&primitive; 5_000]),
        ("distinct", unique.iter().collect::<Vec<_>>()),
        ("nested", vec![&repeated; 5_000]),
        ("procedure", vec![&proc_args; 5_000]),
    ] {
        median(&format!("{name}_string_key_set_5000"), || {
            let mut keys = HashSet::new();
            for args in &inputs {
                keys.insert(specialization_key_from_type_args(black_box(args)));
            }
            black_box(keys);
        });
        median(&format!("{name}_structural_key_set_5000"), || {
            let mut keys = HashSet::new();
            for args in &inputs {
                keys.insert(StructuralTypeKey(black_box(&args[0].1).clone()));
            }
            black_box(keys);
        });
    }
    benchmark_interning(&proc_ty);
    let independently_built = nested(Type::I32, 32);
    median("nested_type_equality_100000", || {
        for _ in 0..100_000 {
            black_box(black_box(&repeated[0].1) == black_box(&independently_built));
        }
    });
}

fn benchmark_interning(proc_ty: &Type) {
    median("shared_type_clones_100000", || {
        for _ in 0..100_000 {
            drop(black_box(black_box(proc_ty).clone()));
        }
    });
    median("intern_existing_complex_type_100000", || {
        let mut types = HashMap::new();
        for _ in 0..100_000 {
            // This models a boundary that still receives Type and must intern it.
            let id = types
                .entry(StructuralTypeKey(black_box(proc_ty).clone()))
                .or_insert(0_u32);
            black_box(*id);
        }
        black_box(types);
    });
    let type_key = StructuralTypeKey(proc_ty.clone());
    let types = HashMap::from([(type_key.clone(), 0_u32)]);
    median("lookup_prebuilt_complex_type_key_100000", || {
        for _ in 0..100_000 {
            black_box(types.get(black_box(&type_key)));
        }
    });
    let type_id = 0_u32;
    median("already_interned_type_id_copies_100000", || {
        for _ in 0..100_000 {
            // This saving requires every relevant boundary to already carry an ID.
            black_box(*black_box(&type_id));
        }
    });
}
