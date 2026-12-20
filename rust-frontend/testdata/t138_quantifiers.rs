// t138_quantifiers — Iterator::any/all over Int and Str elements: both
// are short-circuiting boolean terminals, so the first satisfying (any)
// or first failing (all) element decides, and a later element that
// would flip the answer must not be visited.
fn main() {
    let nums = vec![1, 2, 3];
    println!(
        "{} {} {} {}",
        nums.iter().any(|n| *n > 2),
        nums.iter().all(|n| *n > 0),
        nums.iter().all(|n| *n > 2),
        nums.iter().any(|n| *n < 0)
    );

    let words = vec!["a", "bb", "ccc"];
    println!(
        "{} {}",
        words.iter().any(|w| *w == "bb"),
        words.iter().all(|w| w.len() > 0)
    );
}
