// t90_bool_bitops — Rust's BOOL `|` / `&`: the logical ops that do NOT
// short-circuit (unlike `&&`/`||`). Every case is checked against rustc
// through the executed-stdout oracle, and the call leaves are the point:
// Rust evaluates BOTH sides whatever the left answers, so the lowering
// must hoist both calls (`-o`/`-a` in the test grammar do not short
// circuit either — a `&&` lowering would have skipped `probe(false)`).
//
// Same operators, different type: int `|`/`&` stay arithmetic (a JS
// `|` on booleans stores 1/0 and prints "1", so the pair of operand
// TYPES decides the lowering — bool_bitop, asserted by n1/n2/f below).
fn probe(flag: bool) -> bool {
    if flag {
        println!("probe called");
    }
    flag
}

fn main() {
    let a = true;
    let b = false;
    let c = true;

    // condition position
    if a | b {
        println!("cond-or then");
    } else {
        println!("cond-or else");
    }
    if a & b {
        println!("cond-and then");
    } else {
        println!("cond-and else");
    }

    // a CALL leaf: both sides run (order: left, then right)
    if probe(true) | probe(false) {
        println!("call-or then");
    } else {
        println!("call-or else");
    }
    if probe(false) & probe(true) {
        println!("call-and then");
    } else {
        println!("call-and else");
    }

    // precedence: `&` binds tighter than `|`
    let p = a | b & c;
    println!("p={}", p);
    let q = b | a & c;
    println!("q={}", q);
    let r = b & c | a;
    println!("r={}", r);

    // value position
    let v1 = a | b;
    println!("v1={}", v1);
    let v2 = a & b;
    println!("v2={}", v2);

    // int `|` / `&` are still arithmetic
    let n1 = 6 | 3;
    println!("n1={}", n1);
    let n2 = 12 & 10;
    println!("n2={}", n2);

    // compound assign on a bool is logical (`c |= x` keeps a bool a bool)
    let mut f = false;
    f |= a;
    println!("f={}", f);
    f &= b;
    println!("f={}", f);

    // `|` binds TIGHTER than `==` in Rust (so `x == 1 | x == 2` is a
    // chained comparison and rustc rejects it) — the mixed case is
    // spelled with the parens Rust requires.
    let x = 2;
    if (x == 1) | (x == 2) {
        println!("cmp-or then");
    } else {
        println!("cmp-or else");
    }
}
