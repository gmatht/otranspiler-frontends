// t132_try_return_arm — two arm-body shapes that are everywhere in this
// repo and both refused:
//
//   _ => return None,                     889 arms / 83 files, 450 of
//                                         them literally this line
//   Some(l) => basename(&l, None)?,       pathops.rs, sysinfo.rs
//
//   `"sha256sum" | "sha512sum" => sha(cmd, words)?,`
//
// A `return` in an arm body is target-INDEPENDENT (it leaves the
// enclosing fn wherever it sits), so it needs no binding and the arm's
// BranchTarget does not apply. A `?` is the propagation `let x = expr?;`
// already implemented, one position further out: evaluate once into a
// temp, leave the fn when the value is ABSENT, otherwise bind it.
//
// The propagation is also what this pin measures, because the old code
// exited the PROGRAM when `?` saw an absent value. A helper returning
// the absent value must return it to its caller, who carries on — the
// `done` line below is unreachable under the old Exit rule.
fn maybe(n: i64) -> Option<String> {
    if n > 0 {
        Some("v".to_string())
    } else {
        None
    }
}

// the `let w = maybe(n)?;` shape t60 covers, now continuing into a caller
fn echo(n: i64) -> Option<String> {
    let w = maybe(n)?;
    Some(w)
}

// `return` as an arm body under the fn-tail (Return) target
fn tail(n: i64) -> Option<String> {
    match n {
        0 => return Some("t0".to_string()),
        1 => return None,
        _ => Some("x".to_string()),
    }
}

// `?` as an arm body under a BOUND (Var) target — the shape the corpus
// actually writes (`let perl = match cmd { "uname" => uname(words)?, …
// _ => return None };`). A `?` cannot be an arm body of a fn-tail match
// that returns Option: it yields the PAYLOAD, so the arms would have to
// produce a String for the fn to wrap.
fn bound(n: i64) -> Option<String> {
    let v = match n {
        0 => maybe(n + 1)?,
        1 => return Some("early".to_string()),
        _ => "tail".to_string(),
    };
    Some(v)
}

fn main() {
    println!("{}", echo(1).unwrap_or("absent".to_string()));
    println!("{}", echo(0).unwrap_or("absent".to_string()));
    // the caller CARRIES ON after an absent `?` — this is the line the
    // Exit rule silently swallowed
    println!("done");

    println!("{}", tail(0).unwrap_or("absent".to_string()));
    println!("{}", tail(1).unwrap_or("absent".to_string()));
    println!("{}", tail(5).unwrap_or("absent".to_string()));

    println!("{}", bound(0).unwrap_or("absent".to_string()));
    println!("{}", bound(1).unwrap_or("absent".to_string()));
    println!("{}", bound(5).unwrap_or("absent".to_string()));
}
// expected-stdout:
// v
// absent
// done
// t0
// absent
// x
// v
// early
// tail
