#![cfg(any(target_os = "macos", target_os = "linux"))]

mod arguments;
mod command;
mod json;
mod protocol;
mod proxy;
mod registry;
mod response;
mod session;
mod store;

pub use command::main;

#[cfg(test)]
mod tests;
