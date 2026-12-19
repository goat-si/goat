//! Size guard for the command reply (`CommandValue`). Every command's async call chain holds
//! several of these by value, and in a debug build each one takes its own stack slot, so its size
//! multiplies into every command's stack depth (#6416 overflowed the 2 MiB test-thread stack this
//! way). Large result payloads are boxed; a new large field should be boxed too.

use goat2_contracts::CommandValue;

#[test]
fn command_value_stays_small() {
    let size = std::mem::size_of::<CommandValue>();
    println!("size_of::<CommandValue>() = {size}");
    assert!(
        size <= 2560,
        "CommandValue is {size} bytes (limit 2560): box the new large result field \
         (Option<Box<T>>; serde, ts-rs and schemars read it as T)"
    );
}
