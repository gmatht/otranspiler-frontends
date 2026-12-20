// t100_as_ref — `x.as_ref()` lowers as IDENTITY: it is the shared-borrow
// VIEW every std/serde receiver offers (`Option`, `Result`, `Box`, `Cell`,
// `Mutex`, anything `AsRef<T>`), and under the frontend's standing rule —
// a shared borrow cannot mutate through the original, which is exactly why
// `&x` lowers to `value_expr(x)` — the view IS the value. `Some(x).as_ref()`
// is `Some(&x)`, which erases to `Some(x)`.
//
// The receiver's TYPE is deliberately not consulted: this method was the
// first blocker on 57 of 235 corpus files purely because the receiver was
// unproven (the refusal prints the empty `Ty::Unknown` label), and no
// receiver type can change a borrow into a conversion. Three shapes here,
// all byte-compared against native rustc:
//
//   1. `match` through the view — the Some arm binds `&i32` in Rust and the
//      value in JS; both print the same decimal.
//   2. a string receiver — `String::as_ref()` is `&str`, the same store
//      value under the erasure (0 turbofish sites in the corpus, so the
//      target type is never named).
//   3. statement position — a discarded view is a no-op, and the receiver
//      still evaluates.
fn main() {
    let n: Option<i32> = None;
    let v: Option<i32> = Some(41);
    match v.as_ref() {
        Some(x) => println!("got {}", x),
        None => println!("none"),
    }
    match n.as_ref() {
        Some(x) => println!("got {}", x),
        None => println!("none"),
    }
    let s = "alpha".to_string();
    let r: &str = s.as_ref();
    println!("r {}", r);
    v.as_ref();
}
