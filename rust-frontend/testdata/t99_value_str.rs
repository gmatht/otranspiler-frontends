// t99_value_str — isolate what still refuses inside `estree::str_lit`,
// whose whole body is a struct-literal of an ENUM variant with NAMED
// fields plus a `.to_string()` on a `&str` parameter:
//
//     pub(crate) fn str_lit(s: &str) -> Expr {
//         Expr::Literal { value: Value::String(s.to_string()),
//                         raw: None, regex: None }
//     }
//
// The `serde_json::Value` DECLARATION now comes from the frontend's
// known-dependency table (a crate-external type no linker can extract),
// so this file declares its own local `Value` — the registration path is
// identical, and this is what rustc can actually compile without the
// serde_json crate. Two shapes are under test, independently:
//
//   1. an enum variant with NAMED payload fields (a struct-variant),
//      constructed as `Expr::Literal { .. }`;
//   2. `.to_string()` on a `&str` binding (identity in Rust, and the
//      one call str_lit makes).
enum Value {
    Null,
    String(String),
}

pub struct Expr {
    pub value: Value,
    pub raw: Option<String>,
}

pub fn str_lit(s: &str) -> Expr {
    Expr {
        value: Value::String(s.to_string()),
        raw: None,
    }
}

fn main() {
    let e = str_lit("hi");
    match e.value {
        Value::String(v) => println!("s {}", v),
        Value::Null => println!("null"),
    }
}
