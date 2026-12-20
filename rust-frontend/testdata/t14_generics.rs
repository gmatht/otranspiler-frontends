// t14_generics — generic functions now lower (fn_def supports the
// generic parameter; the emit works, the def is emitted even when
// never called). Output matches rustc.
//
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS.

fn id<T>(x: T) -> T {
    x
}

fn main() {
    println!("x");
}
// expected-stdout:
// x
