// t123_ok_compare — `env::var("X").as_deref() == Ok("0")`, the corpus's
// most-copied env-gate line (275 `.as_deref()` sites, 0 custom
// declarations). It lowered WRONG on the first two attempts and was
// reverted both times; what fixed it was making the TEXT-ness survive
// the hoist:
//
//   - `Ok(<non-empty str lit>)` lowers to that literal under the
//     Ok≡payload / Err≡"" convention. The non-empty gate is what makes
//     the collapse sound: the Err edge ("") can never compare equal to
//     the literal, so an unset variable cannot take the Ok branch.
//   - `infer_ty` types `Ok(text)` as `Opt(Str)` — the same payload
//     convention as `Some(v)` — and eq_op's `textual` accepts an
//     `Opt(Str)` operand. Both matter because by the time eq_op runs the
//     condition has been REWRITTEN: each side is a Path naming a hoisted
//     temp (`__sh2c1` / `__sh2r2`), whose registered type is all that is
//     left of the original expression. When those temps typed Unknown the
//     test fell back to NUMERIC `-eq`, and `test "" -eq 0` is TRUE — so an
//     UNSET variable ran the Ok branch while rustc ran the Err one.
//
// The emitted test is now `$__sh2c1 = $__sh2r2` (string equality).
fn main() {
    // The gate's ambient environment leaves this unset, so the Err side
    // is what the executed-stdout comparison exercises by default.
    let unset = std::env::var("SH2_PIN_DEFINITELY_UNSET");
    if unset.as_deref() == Ok("0") {
        println!("unset-zero");
    } else {
        println!("unset-not-zero");
    }

    // A non-"0" literal on the same unset option: the comparison must be
    // false for the RIGHT reason ("" != "2"), not vacuously.
    if unset.as_deref() == Ok("2") {
        println!("unset-two");
    } else {
        println!("unset-not-two");
    }

    // The `!=` direction on the same operands — `ne` must not flip the
    // operand encoding back to numeric.
    if unset.as_deref() != Ok("0") {
        println!("unset-ne-zero");
    } else {
        println!("unset-eq-zero");
    }
}
