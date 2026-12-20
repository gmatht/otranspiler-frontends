// t139_tuple_match_arm — tuple patterns (plain names and `_`) as MATCH ARMS.
//
// A tuple pattern is fixed arity: `(a, _)` needs a 2-tuple, and the
// `_` binds nothing (it contributes no positional bind).
//
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS.

fn main() {
    let p = (1, 2);
    let r = match p {
        (a, _) => a + 10,
    };
    println!("{}", r);
}
