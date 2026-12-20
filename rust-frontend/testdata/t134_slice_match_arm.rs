// t134_slice_match_arm — `[a, b]` / `[IrExpr::Str(f, _)]` as a MATCH ARM.
//
// Slice patterns worked in `let [ … ] = … else` (t89) but not in a match
// arm, even though the plan is the same one: a length test plus one
// positional bind per element. sysinfo.rs is written exactly this way —
//
//     let idx = match words {
//         [] => 0usize,
//         [crate::ir::IrExpr::Str(flag, _)] => match flag.as_str() { … },
//         _ => 3,
//     };
//
// Three things had to agree, and the first is the one that would have
// been silently WRONG rather than refused: a slice arm makes the match
// ADOPT its subject through setArray. A plain store assign String()s an
// array to "a,b,c", after which every positional read indexes a single
// CHARACTER — the same trap `plan_slice_pattern` documents for `let`.
//
// Both element kinds are below: a payload element (which the arm takes
// apart with the ordinary tag+slot machinery) and a scalar one (which
// exercises the `-eq` length test and plain positional binds).
enum Ir {
    Str(String, usize),
    Num(usize),
}

// a payload-element slice: the subject is wrapped by the call site and
// rebuilt on entry, so `match xs` sees a real array
fn describe(xs: &[Ir]) -> String {
    match xs {
        [] => "none".to_string(),
        [Ir::Str(f, _)] => format!("one-str {}", f),
        [Ir::Num(n)] => format!("one-num {}", n),
        [_, ..] => "many".to_string(),
    }
}

// a scalar-element slice, with an explicit arity test and two names
fn size(xs: &[i64]) -> String {
    match xs {
        [] => "0".to_string(),
        [_] => "1".to_string(),
        [a, b] => format!("2:{}:{}", a, b),
        _ => "many".to_string(),
    }
}

fn main() {
    let empty: [Ir; 0] = [];
    let s = [Ir::Str("cmd".to_string(), 1)];
    let n = [Ir::Num(7)];
    let many = [Ir::Num(1), Ir::Str("x".to_string(), 2)];

    println!("{}", describe(&empty));
    println!("{}", describe(&s));
    println!("{}", describe(&n));
    println!("{}", describe(&many));

    let no: [i64; 0] = [];
    let one = [5];
    let two = [4, 6];
    let three = [1, 2, 3];
    println!("{}", size(&no));
    println!("{}", size(&one));
    println!("{}", size(&two));
    println!("{}", size(&three));
}
// expected-stdout:
// none
// one-str cmd
// one-num 7
// many
// 0
// 1
// 2:4:6
// many
