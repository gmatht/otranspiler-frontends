// t133_variant_rest_pat — `IrExpr::Str(..)` in a pattern: the idiomatic
// way to say "this IS a Str, I do not care which fields". The tuple
// variant arm demanded the FULL arity, so a trailing `..` counted as one
// field and refused with "declared 2, given 1" — the wall that stopped
// pathops.rs's shared word renderer:
//
//     crate::ir::IrExpr::Str(..)
//     | crate::ir::IrExpr::Interpolate(..)
//     | crate::ir::IrExpr::Var(..)
//
// A rest binds nothing, so skipping those fields' reads is exact — the
// struct-variant arm already accepted `V { a, .. }` for the same reason.
// Rust allows only a TRAILING rest, so rustc has rejected every other
// position before this sees it. Both `V(..)` (nothing bound) and
// `V(a, ..)` (a prefix bound) are below.
#[derive(Debug)]
enum Ir {
    Str(String, usize),
    Num(usize),
    Call(String, usize),
}

fn tag(e: &Ir) -> String {
    match e {
        Ir::Str(..) => "str".to_string(),
        Ir::Num(..) => "num".to_string(),
        Ir::Call(..) => "call".to_string(),
    }
}

// a PREFIX binding beside the rest: `s` still lands in its declared slot
fn first(e: &Ir) -> String {
    match e {
        Ir::Str(s, ..) => s.to_string(),
        _ => "-".to_string(),
    }
}

fn main() {
    let a = [Ir::Str("x".to_string(), 1), Ir::Num(2)];
    println!("{}", tag(&a[0]));
    println!("{}", tag(&a[1]));
    println!("{}", first(&a[0]));
    println!("{}", first(&a[1]));
}
// expected-stdout:
// str
// num
// x
// -
