// t73_named_fmt — Rust 2021 implicit-capture format placeholders:
// `{ident}` reads the scope binding (locals, params, match/loop
// bindings), independent of the positional arg sequence — both kinds
// interleave in APPEARANCE order, each lowering to `%s`. `{ident:?}`
// applies the same debug rule as `{:?}`: exact for proven/unproven
// ints, refused for strings (Debug adds quotes/escapes there).
// Refusal pins (asserted by probes, emit must fail): `{prog:#?}`
// (width/precision/fill specs), an untracked `{ident}`, and a
// positional-arg count mismatch — REFUSE > GUESS.
fn main() {
    let who = "world";
    let n = 42;
    println!("hello {who}");
    println!("{} items for {who}", n);
    println!("{n} {who} {n}");
    if n > 40 {
        println!("big {n}");
    }
    println!("{:?}", n);
    println!("{n:?}");
    let joined = make_str();
    println!("tail {who} {joined}");
}

fn make_str() -> String {
    "x".to_string()
}