// t138_string_push — `String::push(char)` on a local built by
// `String::new()`. The local must type as Str (not Unknown, and not an
// array), and the push must lower to string concatenation: a char is a
// one-character Str in this value model, so `s = s + c` is exactly
// Rust's in-place append. This is the first blocker cuda_backend.rs and
// vulkan_backend.rs hit inside their `fn ident`.
fn main() {
    let mut s = String::new();
    s.push('a');
    s.push('b');
    s.push('c');
    println!("{}", s);

    let mut t = String::with_capacity(4);
    t.push('x');
    t.push('y');
    println!("{} {}", t, t);
}
