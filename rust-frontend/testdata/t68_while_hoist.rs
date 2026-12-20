// t68_while_hoist — non-representable while-conditions, hoisted INSIDE
// the loop (the while_stmt restructure: while true { <hoists>;
// if cond {} else { break }; <body> }) so every entry re-evaluates the
// cond exactly like Rust. Three shapes, one per hoist kind:
//   * `i < v.len()` — method leaf; v GROWS mid-loop, so a once-before-
//     the-loop hoist would go stale and the loop would never end.
//   * `j + 1 < v.len()` — arithmetic composite operand (operand() reads
//     $vars/literals only) hoisted whole.
//   * `tick(n)` — a call cond: the hoists-at-body-top placement keeps
//     Rust's exact call count (one per entry plus the failing one — the
//     printed t0..t4 stream pins it).
// A plain `k < 10` cond takes the NO-hoist path (original While shape,
// byte-identical to every pre-existing while test).
fn tick(n: i64) -> bool {
    println!("t{}", n);
    n < 4
}

fn main() {
    let mut v = vec![1, 2, 3];
    let mut i = 0;
    while i < v.len() {
        if i < 3 {
            v.push(9);
        }
        i = i + 1;
    }
    println!("len {} i {}", v.len(), i);

    let mut j = 0;
    while j + 1 < v.len() {
        j = j + 2;
    }
    println!("j {}", j);

    let mut k = 0;
    while k < 10 {
        k = k + 3;
    }
    println!("k {}", k);

    let mut n = 0;
    while tick(n) {
        n = n + 1;
    }
    println!("done {}", n);
}