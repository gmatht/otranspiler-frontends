// t141_tuple_destructure_fn_subject — `let (a, b) = p;` where p is
// proven a tuple via a fn return: the subject hoist adopts the
// tuple's array (arrayItems) so the positional arrayIndex reads see
// the tuple elements (1 and 2).
//
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS.

fn f() -> (i64, i64) {
    (1, 2)
}

fn main() {
    let p = f();
    let (a, b) = p;
    println!("{} {}", a, b);
}
// expected-stdout:
// 1 2
