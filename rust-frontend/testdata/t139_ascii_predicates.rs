// t139_ascii_predicates — the ASCII character-class predicates on a
// one-char receiver: alphabetic is membership in the ASCII letter class,
// digit in the digit class, alphanumeric through the shared runtime op.
// A non-ASCII letter is NOT ascii-alphabetic in Rust, and the class
// contains only ASCII, so the two agree by construction.
fn main() {
    for c in ['a', 'Z', '5', '_', ' ', 'é'] {
        println!(
            "{} {} {}",
            c.is_ascii_alphabetic(),
            c.is_ascii_digit(),
            c.is_ascii_alphanumeric()
        );
    }
    println!("{}", 'q'.is_ascii_alphabetic());
    println!("{}", '7'.is_ascii_alphabetic());
}
