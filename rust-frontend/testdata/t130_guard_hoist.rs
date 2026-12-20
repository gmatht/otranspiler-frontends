// t130_guard_hoist — a GUARD is an If condition in every way that
// matters, but it went straight to `test_string`, which holds only
// `$vars` and literals. So every guard whose leaf is a METHOD CALL hit
// `condition expression` — and that is the first arm of every
// pipeline_native capability file:
//
//     "pwd" if words.is_empty() => { "(require Cwd, Cwd::getcwd())" }
//     "basename" if words.len() == 1 => …
//
// An If condition already ran `hoist_cond_calls` first (which is what
// rewrites `x.is_empty()` to `arrayLen(x) == 0` / `$x = ""`); the guard
// path simply never did. It does now, appending the temps to THAT ARM's
// prelude — exact, because Rust evaluates a guard only after the pattern
// matched and the prelude runs inside the flag test, after the arm's own
// bindings are in place.
//
// Both receiver shapes are below, since `is_empty`'s rewrite is decided
// by the receiver's type: a SLICE (element count, `arrayLen`) and a
// STRING (exact equality with ""). The slice entry points take it as
// their ONLY parameter on purpose — a multi-parameter slice signature
// still binds positionally as a scalar (FRONTEND.md), and arrayLen over
// a scalar is its string length, which would test the binding rule
// instead of the guard rule.

// the "pwd" arm of a capability file: `is_empty` on a slice guard, then
// the SAME pattern again unguarded (reached only when the guard failed —
// the flag lowering has to keep that order)
fn is_pwd(words: &[String]) -> String {
    match "pwd" {
        "pwd" if words.is_empty() => "here".to_string(),
        "pwd" => "noisy".to_string(),
        _ => "other".to_string(),
    }
}

// `len()` guards: the hoisted temp is a PROVEN Int, so the comparison is
// the numeric one, and a later arm sees the same subject again
fn is_size(words: &[String]) -> String {
    let _ = words;
    match "size" {
        "size" if words.len() == 1 => "one".to_string(),
        "size" if words.len() > 1 => "many".to_string(),
        _ => "other".to_string(),
    }
}

// a guard over a STRING receiver, on a non-string subject
fn pick(s: &str, n: i64) -> String {
    match n {
        1 if s.is_empty() => "one/empty".to_string(),
        1 => "one/set".to_string(),
        _ => "other".to_string(),
    }
}

fn main() {
    let empty: [String; 0] = [];
    let one = ["-n".to_string()];
    let two = ["-n".to_string(), "2".to_string()];
    println!("{}", is_pwd(&empty));
    println!("{}", is_pwd(&one));
    println!("{}", is_size(&empty));
    println!("{}", is_size(&one));
    println!("{}", is_size(&two));
    println!("{}", pick("", 1));
    println!("{}", pick("x", 1));
    println!("{}", pick("", 2));
}
// expected-stdout:
// here
// noisy
// other
// one
// many
// one/empty
// one/set
// other
