// t128_result_ok — `result.ok()`, the Result→Option step the corpus takes
// 49 files' worth (`Parser::new(s).parse().ok()?`,
// `std::fs::write(..).ok()?`, `env::var(k).ok()`).
//
// It is an IDENTITY in the store model. A Result is already stored in its
// Option form: `Ok(v)` is the payload, exactly like `Some(v)`, and `Err` is
// `\"\"`, exactly like `None` — the same convention `?`, `is_none`,
// `is_ok`/`is_err` and `unwrap_or` already rest on. So `.ok()` changes no
// byte, and the emptiness test that follows it is the one `Option` uses.
//
// The arm is deliberately NOT gated on the receiver's registered type:
// `Result<T, E>` has no `Ty` of its own here (`Ok(text)` types as `Opt(Str)`
// by convention, and a call returning a Result types as whatever its
// declared return type maps to), so `Parser::new(s).parse().ok()` arrives
// Unknown — and identity is still exact, because rustc has already proved
// the receiver IS a Result.
//
// What this does NOT fix, and the pin says so by staying out of it: the
// RECEIVER must lower. `.ok()` on a refusing call (`str::parse`, `fs::write`)
// is still blocked at that call — the `ok` arm only helps once the producer
// lands.
fn main() {
    let r: Result<&str, ()> = Ok("x");
    if r.ok().is_some() {
        println!("some");
    } else {
        println!("none");
    }

    // the env-var chain the corpus writes most: a Result read, then a
    // presence test (the same emptiness rule `is_ok` uses)
    let e = std::env::var("SH2_T128_NEVER_SET").is_ok();
    if !e {
        println!("absent");
    } else {
        println!("present");
    }
}
