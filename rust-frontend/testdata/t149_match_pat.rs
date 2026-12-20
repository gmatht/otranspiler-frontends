// t149_match_pat — a match arm with a tuple pattern that is not a
// plain name pattern.
fn main() {
    let x = (1, 2);
    match x {
        (1, _) => println!("one"),
        _ => println!("other"),
    }
}
