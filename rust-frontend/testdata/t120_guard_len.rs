// t120_guard_len — a GUARD whose leaf is a method call (`s.len() > 2`
// on a payload binding) now lowers: the guard path runs
// hoist_cond_calls, so the call hoists to a temp and the comparison
// uses that temp. Output matches rustc.
//
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS.

enum E {
    A(String),
    B,
}

fn main() {
    let e = E::B;
    match e {
        E::A(s) if s.len() > 2 => println!("long"),
        E::A(s) => println!("{}", s),
        E::B => println!("b"),
    }
}
// expected-stdout:
// b
