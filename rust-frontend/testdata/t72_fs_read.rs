// t72_fs_read — the whole-file read family:
//
//   std::fs::read(p) / read_to_string(p)  ->  capture(() => { cat p;
//       printf X }) + slice(0, -1)   — the sentinel pair, because the
//   runtime capture applies bash's trailing-newline strip and Rust's
//   fs::read does NOT (a source file always ends in \n; byte-exact
//   without the sentinel). A MISSING file lets cat fail, the sentinel
//   still runs -> slice -> "" -> the None≡"" panic guard fires, which
//   is exactly Rust's Err -> panic (probe-verified: exit 101 both
//   sides; stderr text is best-effort, gates capture stdout only).
//
//   .expect(msg) / .unwrap() on an Opt receiver -> hoisted empty-test
//   If that writes the message >&2 and exec("exit",[101]) (native
//   process.exit(Number(101))). Post-guard the payload is PROVEN
//   non-empty, so it types as the Opt's inner (Str).
//
//   String::from_utf8_lossy(&bytes) -> identity (the store string IS
//   the UTF-8-decoded text — strings-are-bytes, as go-sh's os.ReadFile
//   documents). An EXISTING empty file also reads "" (panic where
//   Rust succeeds) — the option layer's Some("")≡None caveat; no
//   reachable test does that. Absolute paths: the gate runs native and
//   transpiled from different CWDs.
fn main() {
    let bytes = std::fs::read("/etc/passwd").expect("read passwd");
    let content = String::from_utf8_lossy(&bytes);
    if content.contains("root") {
        println!("has root");
    }
    if content.starts_with("root") {
        println!("starts root");
    }
    if !content.is_empty() {
        println!("nonempty");
    }
    let t = std::fs::read_to_string("/etc/hosts").unwrap();
    if t.contains("localhost") {
        println!("hosts ok");
    }
    std::fs::read("/nonexistent-sh2loop-t72").expect("missing panics");
    println!("not reached");
}