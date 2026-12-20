// t104_is_some_and — `o.is_some_and(f)` runs f ONLY when Some: Rust
// skips it on None, so it cannot be evaluated unconditionally. The
// lowering is the branch-in-value shape `unwrap_or_else` already names
// as missing for a lazy default: seed `false`, guard the call behind
// the receiver's non-empty test, drain the branch's own hoists INTO
// the branch.
//
// Both argument forms the corpus uses:
//   1. an inline closure      — `|v| …`, the `map` param rules
//   2. a bare fn ITEM         — `cd.as_ref().is_some_and(expr_has_await)`
//      (shir.rs:67517, the line all 55 render_ext_estree handler files
//      were queued behind)
//
// ORACLE: native rustc, byte-identical stdout. The Some("")≡None edge
// is the option layer's standing caveat (is_none/map/unwrap_or already
// accept it), so the probe never constructs a Some("") — nothing here
// can disagree between the two sides, it either lowers or refuses.
// a comparison, not `.len()`: str::len() counts BYTES and JS
// `.length` counts UTF-16 units, so the frontend refuses it on purpose
// (REFUSE > GUESS) — the predicate must not be what this probe tests.
fn is_abcd(s: &str) -> bool {
    s == "abcd"
}

fn main() {
    // fn-item argument, through the Option<String> chain the corpus uses
    // (`as_deref()` gives Option<&str>, which is what is_abcd takes)
    let cd: Option<String> = Some("abcd".to_string());
    println!("fn-item {}", cd.as_deref().is_some_and(is_abcd));
    let none: Option<String> = None;
    println!("fn-item none {}", none.as_deref().is_some_and(is_abcd));

    // inline closure argument
    let n: Option<i64> = Some(7);
    println!("closure {}", n.is_some_and(|v| v > 5));
    let m: Option<i64> = None;
    println!("closure none {}", m.is_some_and(|v| v > 5));

    // the lazy guarantee is observable: f must NOT run on None
    let mut calls = 0;
    let absent: Option<i64> = None;
    let r = absent.is_some_and(|v| {
        calls += 1;
        v > 0
    });
    println!("lazy {} calls {}", r, calls);
}
