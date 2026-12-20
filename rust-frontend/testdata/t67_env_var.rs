// t67_env_var — std::env::var / var_os as Option<String> under None≡"":
// the call lowers to the STORE read (getVar falls back to process.env,
// and the native oracle runs with the SAME process environment, so the
// branch agrees whether the key is set or unset), and is_ok/is_some
// presence tests lower to the empty test on that read.
//
// Exactness boundary (env_var_key in main.rs): an UNSET key agrees on
// both sides (native Err ≡ transpiled "" ≡ None); a set-but-EMPTY env
// var would read None where Rust says Ok("") — the option layer's
// standing Some("")≡None caveat, and no reachable site hits it.
fn main() {
    // set in any normal environment — both sides read the same env, so
    // this prints identically either way (home-set / home-missing)
    if std::env::var("HOME").is_ok() {
        println!("home-set");
    } else {
        println!("home-missing");
    }
    // a key no environment sets
    if std::env::var("SH2_T67_NEVER_SET").is_ok() {
        println!("never-yes");
    } else {
        println!("never-no");
    }
    // var_os shares the lowering (Option<OsString> ≡ the same read)
    if std::env::var_os("SH2_T67_NEVER_SET").is_some() {
        println!("os-yes");
    } else {
        println!("os-no");
    }
    // unwrap_or_default → the plain read (default is the "" marker)
    let h = std::env::var("HOME").unwrap_or_default();
    if h != "" {
        println!("have-home");
    } else {
        println!("no-home");
    }
}