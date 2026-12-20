// t144_unknown_call — a call to a function the frontend does not know.
// rustc has no `foo`, so the pin shims it the way t103 shims
// serde_json::Value: the callee is defined in this file, which makes
// the example valid Rust (the native oracle compiles it) while the
// call still goes through the plain function-call path.
fn foo(i: i64) -> i64 { i }
fn main() {
    let x = foo(1);
    println!("{}", x);
}
