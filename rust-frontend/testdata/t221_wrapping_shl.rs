fn main() {
    let x: i32 = 10;
    println!("{}", x.wrapping_shl(32));
    println!("{}", x.wrapping_shl(33));
    println!("{}", x.wrapping_shl(1));
    let y: u64 = 5;
    println!("{}", y.wrapping_shl(64));
    println!("{}", y.wrapping_shl(65));
}
