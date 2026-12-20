// t126_nested_items — items DECLARED INSIDE A FUNCTION BODY.
//
// `fn outer() { fn helper() {} helper(x) }` used to refuse outright
// ("nested item declarations"), which was the first blocker on 7 files —
// several of them declare a private helper right where it is used
// (`sh_backend.rs`'s `fn expr_names`, `cmp.rs`'s `static WORD`, …).
//
// The lift is exact because a nested `fn` / `struct` / `enum` / `const` /
// `static` is CAPTURE-FREE: unlike a closure it cannot see the enclosing
// locals, so moving it to the top level denotes the same code and its call
// sites keep the bare name they already spell. A nested item that SHADOWS
// an outer one of the same name is RENAMED (`__sh2_nested_<n>_<name>`) and
// its call sites in the declaring block are rewritten: the flat table
// cannot express the shadow, but the scoped rename denotes the same code.

// A top-level name the body's `scale` shadows. Calls in `outer` and its
// sibling `scale_twice` must resolve to the BODY's `scale`; the call in
// main must still resolve to this one.
fn scale(v: i64) -> i64 {
    v + 100
}

fn outer(x: i64) -> i64 {
    // a nested const (const-folded like any other)
    const BONUS: i64 = 2;

    // a nested fn, called below and from another nested fn
    fn scale(v: i64) -> i64 {
        v * 3
    }
    fn scale_twice(v: i64) -> i64 {
        scale(scale(v))
    }

    // one call per statement: a call inside an ARITHMETIC expression is a
    // separate wall ("expression in arithmetic"), not the item lift's
    let s = scale_twice(x);
    s + BONUS
}

// A nested item is scoped to its BLOCK: the inner `pick` shadows only
// inside the if body, so the call after the if still reads the outer one.
fn scoped(x: i64) -> i64 {
    fn pick() -> i64 {
        3
    }
    let a = pick();
    if a == 3 {
        fn pick() -> i64 {
            4
        }
        println!("scoped {}", pick());
    }
    a * x
}

fn main() {
    println!("{}", scale(1));
    println!("{}", outer(1));
    println!("{}", outer(2));
    println!("{}", scoped(1));
}
