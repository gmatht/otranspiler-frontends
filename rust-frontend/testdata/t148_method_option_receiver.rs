// t148_method_option_receiver — a method call on an option receiver.
fn main() {
    let x = Some(1);
    let y = x.unwrap_or_default();
    println!("{}", y);
}
