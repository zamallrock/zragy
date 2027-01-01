// Short-lived PreInvocation hook binary for ZRagy (exits immediately after emitting JSON).

use std::io::{self, Read};
use zragy::hook_logic::handle_pre_invocation;
use zragy::storage::zragy_home;

const MAX_HOOK_STDIN_BYTES: u64 = 16 * 1024 * 1024;

fn main() {
    let mut buf = Vec::new();
    let _ = io::stdin()
        .take(MAX_HOOK_STDIN_BYTES + 1)
        .read_to_end(&mut buf);
    if buf.len() as u64 > MAX_HOOK_STDIN_BYTES {
        println!("{{}}");
        return;
    }
    let stdin_buf = String::from_utf8_lossy(&buf);
    let base = zragy_home();
    let out = handle_pre_invocation(&base, &stdin_buf);
    println!("{}", out);
}
