// t150_ascii_more — the rest of the ASCII character-class predicates on a
// one-char receiver: uppercase / lowercase / hexdigit / whitespace. Each is
// membership in its ASCII class, so a non-ASCII char (é) answers false
// everywhere, and whitespace excludes the vertical tab, exactly as Rust does.
fn main() {
    for c in ['a', 'Z', '5', '_', ' ', '\t', '\u{b}', 'é'] {
        println!(
            "{} {} {} {}",
            c.is_ascii_uppercase(),
            c.is_ascii_lowercase(),
            c.is_ascii_hexdigit(),
            c.is_ascii_whitespace()
        );
    }
    println!("{} {}", 'F'.is_ascii_hexdigit(), 'g'.is_ascii_hexdigit());
}
