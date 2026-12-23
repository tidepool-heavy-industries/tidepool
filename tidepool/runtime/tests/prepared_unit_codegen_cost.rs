//! Measure checked cell preparation, Cranelift images and runtime installation
//! on one resident machine. The machine charges each compiled image once.

use super::compiler_test_support::{BenchmarkNotebook, MeasuredBind};

/// Print the `prepared compile` and `prepared install` attribution events to
/// stdout, so a `--no-capture` run reads the per-stage breakdown beside the
/// per-unit table. Ignored if a subscriber is already installed.
fn install_stage_trace() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filter = tracing_subscriber::EnvFilter::new(
        "warn,tidepool_codegen::prepared_compile=info,tidepool_runtime::prepared_install=info",
    );
    // best-effort: a prior test in the process may already own the global
    // subscriber; this one is then simply not installed.
    drop(
        tracing_subscriber::registry()
            .with(filter)
            .with(
                tracing_subscriber::fmt::layer()
                    .without_time()
                    .with_target(true),
            )
            .try_init(),
    );
}

/// Group a turn's prepared tops by defining unit and module, so the shape of
/// what each unit re-projects is visible: which modules the projection keeps
/// bodies for, and how many tops each contributes.
fn dump_tops(prepared: &tidepool_repr::execution_schema::PreparedProgram) {
    use std::collections::BTreeMap;
    use tidepool_repr::execution_schema::Group;
    let mut by_module: BTreeMap<(String, String), usize> = BTreeMap::new();
    for group in prepared.bindings() {
        let tops = match group {
            Group::NonRecursive(top) => std::slice::from_ref(top),
            Group::Recursive(tops) => tops.as_slice(),
        };
        for top in tops {
            *by_module
                .entry((top.identity.unit.clone(), top.identity.module.clone()))
                .or_default() += 1;
        }
    }
    let total: usize = by_module.values().sum();
    println!("[tops] {total} tops across {} modules", by_module.len());
    let mut rows: Vec<_> = by_module.into_iter().collect();
    rows.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for ((unit, module), count) in rows {
        println!("[tops]   {count:>5}  unit={unit} module={module}");
    }
    println!("[tops] globals declared: {}", prepared.globals().len());
}

fn report(label: &str, measured: &MeasuredBind) {
    println!(
        "[unit-cost] {label:<28} world={:>6}ms images={:>6}ms install_run={:>6}ms \
         functions={:>5} code_bytes={:>8} imports={:>5}",
        measured.compile.as_millis(),
        measured.images.as_millis(),
        measured.install_run.as_millis(),
        measured.functions,
        measured.code_bytes,
        measured.imports,
    );
}

/// The second of two equivalent binding shapes should import shared support
/// and generate fewer functions. The remaining bindings exercise library
/// calls and references to the checked results of earlier cells.
#[test]
fn a_later_unit_reuses_an_earlier_unit_s_generated_code() {
    install_stage_trace();
    let mut notebook = BenchmarkNotebook::new();
    let mut unit = |label: &str, text: &str| {
        let measured = notebook.measure_bind(text, |program| {
            if std::env::var_os("TIDEPOOL_UNIT_COST_DUMP_TOPS").is_some() {
                dump_tops(program);
            }
        });
        report(label, &measured);
        measured
    };
    let first = unit("trivial bind", "a <- pure (1 :: Int)");
    let second = unit("trivial bind again", "b <- pure (2 :: Int)");
    unit(
        "library text",
        "c <- pure (T.length (T.toUpper (T.pack \"hello\")))",
    );
    unit("references earlier units", "d <- pure (a + b + c)");
    unit(
        "library list",
        "e <- pure (L.sum (L.sort [d, 3 :: Int, 1]))",
    );

    // The checked expression path discards its result. A final captured tuple
    // forces and observes the five retained values through their selected imports.
    let observed = notebook.measure_bind("observed <- pure (a, b, c, d, e)", |_| {});
    assert_eq!(observed.result, serde_json::json!([1, 2, 5, 8, 12]));

    assert!(first.functions > 0, "the first unit compiled no functions");
    assert!(second.imports > 0, "the second unit used no imports");
    assert!(
        second.functions < first.functions,
        "the second unit regenerated the first unit's code: first={} functions, second={} functions",
        first.functions,
        second.functions,
    );
}
