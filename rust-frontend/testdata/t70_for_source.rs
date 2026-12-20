// t70_for_source — the three NON-PATH for-over-array sources, each
// hoisted once before the loop (Rust evaluates the into_iter source
// exactly once, so the hoist is exact):
//   1. inline vec! literal  -> setArray (native array, no coercion)
//   2. fn-call result       -> setArray move (a Vec rides
//      arrayItems -> setArray's Array.isArray splice, NEVER the
//      scalar assign: the core renders a store-read rhs as
//      `sh2.vars.t = String(...)`, which stringifies an array to
//      "5,6" and every arrayIndex then reads characters)
//   3. struct field path    -> same setArray move
// Also pins: Vec::new() + push (the empty-array ctor types the local
// as Arr with UNPROVEN length — a loop bound must read arrayLen, not
// a frozen 0) and int .to_string() (decimal text via an ${}
// substitution — never a raw `.toString()` on an unparenthesized
// Arith receiver).
struct P {
    stmts: Vec<String>,
}

fn stmts_of(n: i64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < n {
        out.push((i * 2).to_string());
        i += 1;
    }
    out
}

fn main() {
    for x in vec!["1".to_string(), "2".to_string(), "3".to_string()].iter() {
        println!("{}", x);
    }
    println!("lit");
    for w in stmts_of(4).iter() {
        println!("{}", w);
    }
    println!("call");
    let p = P { stmts: vec!["5".to_string(), "6".to_string()] };
    for w in p.stmts.iter() {
        println!("{}", w);
    }
    println!("field");
}
