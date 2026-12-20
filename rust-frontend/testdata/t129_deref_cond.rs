// t129_deref_cond — `if *cond` / `while *cond`: a DEREF of a `&bool` used
// as the WHOLE condition. This was the first blocker on three capability
// files, all of which open with
//
//     let NativeCtx::Exec { call, cond } = ctx else { return None; };
//     if *cond { return None; }
//
// The store holds VALUES, not pointers — a `&bool` argument erased at the
// call boundary and the local holds the bool itself — so the deref is
// IDENTITY here. That is the same rule `operand()`'s deref arm already
// applied to a comparison operand (`*d > 4`, where an `iter()` chain yields
// `&T`); the condition path simply had no arm for it and refused "unary
// operator in condition".
//
// The bare path then meets the ordinary proven-bool rule, which is why the
// parameter's declared type matters: `cond: &bool` types as Bool, so the
// test string is the bool comparison the rest of the frontend emits.
fn emit(cond: &bool) -> i64 {
    if *cond {
        1
    } else {
        0
    }
}

fn count_down(run: &bool) -> i64 {
    let mut n = 0;
    let mut go = *run;
    while go {
        n = n + 1;
        if n > 2 {
            go = false;
        }
    }
    n
}

fn main() {
    let yes = true;
    let no = false;
    println!("{}", emit(&yes));
    println!("{}", emit(&no));
    println!("{}", count_down(&yes));
    println!("{}", count_down(&no));
}
