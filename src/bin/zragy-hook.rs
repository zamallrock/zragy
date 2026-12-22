// Short-lived PreInvocation hook binary for ZRagy (exits immediately after emitting JSON).

use std::io::{self, Read};
use zragy::hook_logic::handle_pre_invocation;
use zragy::storage::zragy_home;

fn main() {
    let mut stdin_buf = String::new();
    let _ = io::stdin().read_to_string(&mut stdin_buf);
    let base = zragy_home();
    let out = handle_pre_invocation(&base, &stdin_buf);
    println!("{}", out);
}
