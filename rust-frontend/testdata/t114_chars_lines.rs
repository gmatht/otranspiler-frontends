// t114_chars_lines — for-loop SOURCES over a string: `s.chars()` and
// `s.lines()`, the two shapes that blocked the `for-loop iterator`
// class (4 corpus files: convert_examples, scan_backend, commands,
// all_nodes). Each hoists its receiver ONCE into a native array behind
// a runtime call and then rides the ordinary array index-loop:
//
//   strChars(s) — Unicode scalar values, so a non-BMP char is ONE
//   element where split("") would yield two UTF-16 surrogate halves,
//   and "" iterates zero times.
//   strLines(s) — Rust's exact rule: split on \n, strip \r only as
//   part of a \r\n terminator, and a final newline yields NO trailing
//   empty line; an unterminated final \r is CONTENT.
//
// Every branch below is byte-matched against rustc's own stdout by
// the gate — the CRLF/blank/lone-CR mix and both empty strings
// included, because those are exactly where a plain split() differs.
fn show_chars(s: &str) {
    for c in s.chars() {
        print!("[{}]", c);
    }
    // not an empty `println!()` — syn needs a format STRING literal
    // there, so the blank line is printed explicitly
    println!("{}", "");
}

fn show_lines(text: &str) {
    for line in text.lines() {
        println!("<{}>", line);
    }
}

fn main() {
    // code POINTS: a, é, 😀, z — four elements, not six
    show_chars("aé\u{1F600}z");
    show_chars("");
    for c in "xy".chars() {
        print!("{}|", c);
    }
    println!("{}", "");

    // \r\n terminator, interior blank, trailing \n, lone \r at the end
    show_lines("a\r\n\nb\r");
    show_lines("one\ntwo\n");
    show_lines("");
    show_lines("\n");

    // an owned String receiver — to_string() is identity on a Str, so
    // the proven receiver is the binding itself
    let owned = "p\nq".to_string();
    for line in owned.lines() {
        println!("L {}", line);
    }
}