// t118_string_methods — the string-method batch, each modeled on
// Rust's own rule:
//   * `replace` replaces EVERY non-overlapping occurrence left to
//     right — String.prototype.replaceAll (`replace` would do only
//     the first);
//   * the affix strippers answer Some(rest)/None and are read here
//     through unwrap_or (None ≡ "" under the store's option model,
//     t109) — both cases below HIT, the miss falls to the fallback;
//   * `is_ascii_alphanumeric` on a CHAR (rustc has no str method —
//     char is THE census shape: cuda_backend/vulkan_backend classify
//     a char in a scan loop, and char ≡ a 1-char string in the store,
//     so the same strIsAsciiAlnum predicate answers it exactly).
fn main() {
    let s = "pre-fix-123";
    let t = s.replace("-", "+");
    println!("{}", t);
    println!("{}", s.strip_prefix("pre").unwrap_or("?"));
    println!("{}", s.strip_suffix("123").unwrap_or("?"));
    let d = '-';
    if d.is_ascii_alphanumeric() { println!("char alnum"); } else { println!("char punct {}", d); }
    let g = '7';
    let ok = g.is_ascii_alphanumeric();
    if ok { println!("digit {}", g); }
    let mut n = 0;
    for c in "a1-b2".chars() {
        if c.is_ascii_alphanumeric() { n += 1; }
    }
    println!("{}", n);
}
