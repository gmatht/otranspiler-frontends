// t96_loop_tail — `loop` in the two positions the tail rule allows:
//
//   1. STATEMENT position: `loop { … }` lowers to the constant-true
//      While the `while let` form already emits (`1 -eq 1`), with
//      `break` / `continue` as the core's own statement nodes.
//   2. a DIVERGING loop as a value-returning fn's TAIL — the bc.rs
//      `cmp_level` shape. rustc accepts it only because the loop can
//      never complete normally (type `!`), so every value path is a
//      `return` INSIDE it and the statement itself needs no value.
//      This is the refusal that dropped `Eval_cmp_level` and, with it,
//      nine render_ext_estree/handlers files.
//
// `break <value>` and labeled loops still refuse — pinned separately by
// t97_loop_value_refuse. Oracle: native rustc compile+run vs A1 ->
// ESTree -> JS, byte for byte.

// statement position: break AND continue, an inner `continue` skipped
// iteration excluded from the sum
fn scan(limit: i32) -> i32 {
    let mut i = 0;
    let mut sum = 0;
    loop {
        i += 1;
        if i == 3 {
            continue;
        }
        if i > limit {
            break;
        }
        sum += i;
    }
    sum
}

// TAIL position: the loop never exits normally — `pick` returns from
// inside it every time, exactly like `cmp_level`'s `return Ok(v)`
fn pick(x: i32) -> i32 {
    let mut v = 1;
    loop {
        if x > 10 {
            return v;
        }
        if v > 100 {
            return -v;
        }
        v = v * 2;
    }
}

fn main() {
    println!("sum {}", scan(5));
    println!("p1 {}", pick(3));
    println!("p2 {}", pick(11));
    println!("p3 {}", pick(1000));
}
